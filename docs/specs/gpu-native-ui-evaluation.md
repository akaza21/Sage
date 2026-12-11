# GPU-Native Rust UI Architecture Evaluation: Tauri 2 vs. Anomaly Rune vs. Zed GPUI

| Metadata | Value |
|---|---|
| **Status** | Living Architecture Decision Record (ADR) — Owner Decisions Locked (Backend-First + GPUI Spike Path); Section 11 audited by Opus 5.5 High (corrections in §11.5) and synced with companion spec Revision 2 (companion verdict **GTG**, Pass 2, 2026-12-10) |
| **Target Codebase** | Sage (`Cargo.toml` workspace: 25 pure-Rust library crates + `src-tauri` shell + React 19 / TypeScript 6 / CodeMirror 6 WebView) |
| **Primary Author (Pass 1 & Section 11)** | Gemini 4 Neon (High) |
| **Independent Reviewer & Co-Author (Pass 2 & GTG Gate)** | Claude Opus 5.5 (High) — see Section 10 |
| **Baseline Codebase Metrics** | **439,864 prod LOC** / **482,779 test LOC**, measured at HEAD `b9e6a7ba8` (2026-12-10) with `node scripts/line-count-ratchet.mjs` (the checked-in `scripts/line-count-baseline.json` ratchet snapshot from 2026-12-08 reads 427,526 / 475,300 and already trails HEAD by +12,338 prod lines); Release `sage.exe` = **39.89 MiB** (`docs/performance/rust-audit-evidence.md`); Initial static web closure = **95,022 B gzip measured against a 97,800 B cap** (`docs/performance/budgets.json`) |
| **Live Akaza Baseline (`sage.exe` @ `b9e6a7ba8`)** | **371.4 MB total Private bytes** across 5 live chats & 4 harnesses (**`25.1 MB`** Rust `sage.exe` host vs. **`346.3 MB`** WebView2 tree = 93.2%, incl. **`186.0 MB`** WebView2 GPU process); **`3,543 ms`** cold start (`FirstPaint`/`FirstInteractive`); **`0`** crashes / panics / EPIPE / `ERROR`s |
| **Options Evaluated** | **Option A:** Stay on Tauri 2 + React/WebView2 (Simplified & Hardened) · **Option B:** Migrate UI to Anomaly Rune (`anomalyco/rune`) **[RULED OUT]** · **Option C:** Migrate UI to Zed GPUI (`zed-industries/gpui` + `longbridge/gpui-component`) **[TARGET TO VALIDATE VIA SPIKE]** |
| **Locked Direction (2026-12-10)** | **Backend-First → `crates/sage-ui-model` → Timeboxed 2-Week GPUI Spike.** Fix harness resilience and move UI presentation state into Tauri-free Rust view-models first (companion spec: `docs/specs/harness-resilience-and-viewmodel.md`), then empirically validate `zed-industries/gpui` + `longbridge/gpui-component` and the cross-OS browser engine (lazy opt-in CEF sidecar vs. portable `wry` OS WebViews) on Windows, macOS, and Linux before committing to a full UI port. See Section 11. |

---

## 1. Executive Summary

### The Brutally Honest Verdict

Migrating Sage's UI from **Tauri 2 + React/WebView2** to **Anomaly's Rune (`anomalyco/rune`)** or **Zed's GPUI (`zed-industries/gpui`)** right now would be a **high-risk, 9-to-18-month full frontend + browser-host rewrite** that **does not solve Sage's primary engineering pain points** (cross-harness bug whack-a-mole, feature velocity, and dual-mode Agent/Editor UX polish), while introducing severe new risks around **pre-release framework churn, Windows DX12/IME/accessibility edge cases, missing CodeMirror-class editor maturity, and embedded browser regressions**.

The core facts verified directly against Sage's repository and upstream projects:

1. **Sage's backend is already architecturally insulated — the rewrite surface is still massive.**
   `scripts/cargo-layering-policy.mjs` and `deny.toml` strictly enforce zero direct or transitive `tauri`/`wry`/`tao` dependencies across all **25 library crates under `crates/`** (**216,677 prod LOC / 224,006 test LOC** at HEAD). Virtually **100% of Sage's ACP engine, harness bindings, SQLite stores, Git CLI, workspace watcher, voice dictation, and browser domain logic survive untouched**. However, moving off Tauri still requires rewriting **160,431 prod lines of TypeScript/TSX/CSS** (`src/`), **12,253 prod lines (19,311 incl. tests) of WebView2/CDP native browser hosting** (`src-tauri/src/browser/`), ~10k lines of shell/window glue, and **205,466 lines of UI/Playwright tests** — roughly **~180k production lines** of battle-tested desktop workbench UI.
2. **Upstream harness wire drift is orthogonal to the UI toolkit — but UI-layer bugs are not a rounding error.**
   Claude Code, Codex, Antigravity, Pi, and OpenCode protocol regressions live in upstream CLI wire drift and Rust translation/runtime state machines (`crates/sage-acp-*` and `crates/sage-binding-*` = ~157k prod Rust lines, ~322k incl. tests), *not* in React or WebView2. Changing the UI renderer will not stop Claude Code or Codex from breaking wire formats on Tuesday; it will only add GPU swapchain, IME, text selection, and upstream framework breaking-change whack-a-mole on top of harness whack-a-mole. *(Pass 2 correction: a path heuristic over 448 fix commits since 2026-07-31 found frontend-UI paths touched by 157 fixes vs. 128 for harness/runtime crates — the UI layer is Sage's largest single fix locus. A toolkit swap does not remove those bugs; it re-bases them onto a new stack. See Sections 5.1 and 10.)*
3. **Sage is NOT `opencode-rune` — Sage's Editor Mode and Full In-App Browser raise the bar dramatically.**
   `opencode-rune` is an Agent-first client: it needs virtualized code *views* (`opencode-code-view`), split diffs (`rune_kit::diff`), a terminal (`libghostty-vt`), and an optional lazy CEF browser pane. Sage's product invariants (`AGENTS.md`) require a **full two-mode workbench**: a CodeMirror 6 Editor mode that mounts **595,001-line (52.5 MB) files in 139.7 ms** in headless Playwright Chromium (`docs/performance/measured-budgets.json`), syntax-tree Outline, Workspace Find & Replace, Git gutter revert, sandboxed HTML iframe artifacts, AND a deep in-app browser with AES-256-GCM password autofill, Windows Hello, device emulation, element annotation, pinned apps, and agent CDP control (the deep browser features are **Windows/WebView2-only today**; they are compiled out with `cfg(windows)` on macOS). Sage's editor has **no LSP / Go to Definition**, which lowers the editor-parity bar somewhat. Neither Rune nor GPUI (without Zed's **GPL-3.0** `editor` crate) gives Sage feature parity here without massive custom engineering.
4. **Sage's Tauri 2 frontend is fast in fixture measurements — and its worst pain points are fixable without a rewrite.**
   Measured budgets (`docs/performance/measured-budgets.json`, recorded by `tests/ui/*.spec.ts` in headless Playwright Chromium against the `ui-fixture` harness — **not** the live WebView2 app) hit **34.4 ms P95 chat switch**, **17.5 ms P95 input-to-paint**, **0.033 React commits/scroll frame**, and a **95.0 kB gzip initial closure (97.8 kB cap)**. Where Tauri genuinely hurts — idle WebView2 RAM, 290 manual IPC command wrappers, cross-OS WebView drift, and slower agent visual testing — Sage can adopt Anomaly's highest-leverage architectural patterns (deterministic headless PNG+accessibility snapshotting, Rust-to-TS IPC codegen, extending the existing weekly harness wire-drift CI, and pure-Rust extraction of remaining `src-tauri/` logic) in **weeks rather than quarters**, while keeping the crate wall clean so a future native shell remains a one-layer swap once Rune or GPUI reaches 1.0 maturity. *(Pass 2 disputes "one-layer swap": ~136k LOC of TS, including stateful projection logic, sits above that wall. See Section 10.5.)*

---

## 2. Deep Technical Comparison Matrix

| Dimension | Option A: Stay on Tauri 2 + React (Simplified) | Option B: Anomaly Rune (`anomalyco/rune`) | Option C: Zed GPUI (`zed-industries/gpui` + `gpui-component`) |
|---|---|---|---|
| **License & Compatibility with Sage (`Apache-2.0`)** | **MIT / Apache-2.0** (Tauri 2, React, CodeMirror 6, xterm.js). Fully compatible. | **MIT** (`anomalyco/rune` & `anomalyco/opencode-rune`). Fully compatible. | **`gpui`: Apache-2.0**; **`longbridge/gpui-component`: Apache-2.0**. **CRITICAL TRAP:** Zed's actual `editor` crate is **GPL-3.0-or-later** — unusable in Apache-2.0 Sage. |
| **Maturity & Release Discipline** | Production-stable (`tauri 2.11.5`, `react 19.2.8`, `CodeMirror 6`). Semver crates on crates.io & npm. | **Pre-release** (several thousand GitHub stars; counts vary by source). Not published on crates.io: consumers pin a git `rev` on Rune's `dev` branch **and** add `[patch.crates-io]` entries pointing `winit`, `wgpu-hal`, `parley`, and `accesskit_*` at Anomaly's forks. `opencode-rune` ships continuous `v0.0.0-dev-<n>` builds. High API churn. **Blocked today by Sage's `deny.toml` (`unknown-git = "deny"`, `allow-git = []`).** | **Pre-1.0 standalone** (`zed-industries/gpui` spun out to crates.io ~v0.3.x). Production-proven inside Zed, but breaking minor releases persist. |
| **Rendering Pipeline** | OS WebView (`WebView2`/Chromium on Win, `WKWebView` on macOS, `WebKitGTK` on Linux). | Custom **`wgpu`** renderer (DX12 / Metal / Vulkan / WebGPU): single-instanced 128B uber-quad SDF pass, analytic Gaussian shadows, **Windfoil / Slug / LCD** GPU vector-outline text, analytic spring physics on render thread. | Custom GPU engine: **Metal** (macOS), **DirectX 11 + DirectWrite** (Windows), **Vulkan** (Linux; Blade historically, wgpu in newer builds). Hybrid immediate/retained element trees without a VDOM, targeting 120 FPS. |
| **Layout & Text Stack** | Browser Blink/WebKit CSS Flexbox/Grid + HarfBuzz/DirectWrite/CoreText. Battle-tested for RTL, CJK, emoji, copy/paste, print. | **`Taffy`** (`rune-taffy` flex/grid/block) + **`Parley` + `HarfRust` + `skrifa` + `fontique`** (`rune-text`) + DirectWrite/CoreGraphics matched rasterization. | **`Taffy`** flexbox layout + platform text shapers (CoreText / DirectWrite / Cosmic-Text). |
| **Windows Readiness** | **Tier-1** (WebView2 is Chromium-based, built into Win10/11). Native Win32/COM hooks already working in Sage. | **Active but bleeding-edge** (DX12/DXGI). Real recent scars confirmed in upstream issues: a 60 Hz timer floor for poll-driven frames on 120 Hz+ panels, and DXGI live-resize lag/stretching (fixed in steps on `dev` via `ResizeSync`). Pass 1 also cited NVIDIA command-list overhead and `EnumAdapterByLuid` device-loss guards; Pass 2 did not independently verify those two. | **Mature in Zed** (DirectX 11 + DirectWrite + Win32). More conservative driver compatibility than custom DX12/wgpu swapchains, though `gpui-component` WebView/IME edges lag macOS. |
| **macOS & Linux Readiness** | macOS `WKWebView` & Linux `WebKitGTK` work, **but** WebKit CSS/CDP/font parity diverges from Windows WebView2. Concretely today: Sage ships only a Windows installer and a universal macOS DMG (no Linux package); on macOS the in-app browser's CDP, annotate, device-emulation, clear-data, and password-vault paths are compiled out (`cfg(windows)` in `src-tauri/src/browser/`); and `npm run dev` refuses to run on macOS because WKWebView has no per-profile data directory. | **Identical pixel-for-pixel UI** across macOS Metal, Windows DX12, Linux Vulkan, WebGPU. | **Identical UI** across macOS Metal, Windows DX11, Linux Vulkan. macOS is Zed's Tier-1 primary platform. |
| **Code Editor Story (Sage Editor Mode)** | **CodeMirror 6** already integrated: 595k-line files mount in 139.7 ms (headless Chromium), 7 language packages, box select, regex find/replace worker, Git gutter + revert, Go to Line, mixed-EOL handling. No LSP / Go to Definition. | **Major Gap:** `rune-edit` (`TextEdit`) is a rich composer/multi-line widget; `opencode-code-view` is a virtualized code/diff viewer. No CodeMirror-class full IDE editor crate exists yet. | **Moderate Gap:** Cannot use Zed's GPL-3.0 `editor`. `longbridge/gpui-component` offers a rope-backed Apache-2.0 code editor (rated for ~200k-line files, Tree-sitter highlighting, LSP client hooks), but lacks Sage's exact CodeMirror workflows and requires deep integration. |
| **Terminal Story** | `xterm.js 6.0` (lazy chunk, 89.9 kB gzip cap) + Sage's existing Rust ConPTY/Unix PTY (`src-tauri/src/user_terminal/`). | **`libghostty-vt`** + ConPTY/PTY. Fast, modern VT engine (Kitty keyboard, reflow), **but requires a version-pinned Zig toolchain** in local and CI builds. On Windows the static `ghostty-vt-static.lib` is not accepted by MSVC `link.exe`, so an MSVC build must ship `ghostty-vt.dll` (or move to a clang/GNU target). | Must integrate `alacritty_terminal` (pure Rust, Apache-2.0) or `libghostty-vt` (Zig build dep) + custom GPU grid painter. |
| **In-App Browser & Sandboxed HTML Artifacts** | **Native WebView2 child webviews** already wired (`crates/sage-browser` + `src-tauri/src/browser/`, full CDP, password vault, device toolbar, annotate, sandboxed HTML `<iframe>`). The deep features are Windows-only. | **Lazy CEF sidecar** (`apps/browser-engine`, ~127–142 MB CEF download per OS/arch plus a ~2–3 MB wrapper). Zero RAM if unused, but requires porting 12k prod LOC of WebView2 COM/CDP/password/download plumbing to CEF + offscreen compositing. | Experimental `gpui-component` `webview` feature (built on `wry`; native WebView child HWND with airspace/Z-order clipping issues) OR build a custom lazy CEF sidecar from scratch. |
| **Markdown & Mermaid** | `markdown-it` + `mermaid 12.4` (lazy chunk) + DOM selection/annotation + SVG export. | Native Markdown + **`rune-mermaid`** (`feature = "mermaid"`) inside `rune-kit` — crisp vector rendering without a browser, though diagram-type coverage vs. Mermaid 12.x must be audited. *(Pass 2 could not independently confirm this crate's scope.)* | `gpui-component` Markdown view; **no native Mermaid renderer** (would require Rust layout/SVG port or WebView fallback). |
| **Accessibility & IME** | Native browser DOM ARIA + Windows UIA / VoiceOver + native OS IME built in. | **`AccessKit`** + native OS IME bridges (Windows IMM32, macOS `NSTextInputClient`, Wayland `zwp_text_input_v3`). Promising, still maturing on complex rich-text edge cases. | AccessKit bridge now present in GPUI (roles/labels/states builders, `a11y` example). Zed shipped for years with no screen-reader support; component-level coverage for editors, virtualized lists, and custom text inputs is still incomplete, and Windows CJK/dead-key IME has historically lagged macOS. |
| **Agent Visual Self-Verification** | Currently split: fast Vitest/JSDOM + Playwright against `tests/ui/simulator`, plus slower live desktop `npm run dev` / `sage.exe` checks. **Improvable** via `sage-dev-bridge` + CDP snapshotting. | **Best-in-class:** Native **`rune-headless`** offscreen runtime renders deterministic PNGs, dumps AccessKit element trees, accepts JSON scripted input, steps virtual clocks (e.g., 50 ms), and scripts native dialogs (`FileDialogs::scripted`). | **`#[gpui::test]`** headless test harness excels at state/interaction tests, but lacks Rune's turn-key agent PNG+tree+virtual-clock CLI out of the box. |
| **UI Iteration & Build Speed** | **<200 ms Vite HMR** for TS/CSS tweaks; full Rust rebuild only when touching Rust backend. | Rust UI changes hit **slow `rustc` + link cycles** (est. 10–40s+ incremental in a 26-member workspace). Mitigated *only* for scripted panels via **`rune-luau`** (`--plugin-hot`), adding a second UI language (Luau) and FFI boundary. | **Slowest UI DX:** Pure Rust UI with macro/builder-heavy trees; every padding/color tweak triggers Rust incremental compile + link. No built-in hot-reload scripting layer. |
| **Bus Factor & Ecosystem** | Massive (Tauri, React, Vite, CodeMirror, npm). | **High risk:** Small Anomaly core team (`@Hona`, Kit Langton et al.) driving `dev` rapidly primarily for OpenCode's priorities. | **Medium risk:** Backed by Zed Industries (well-funded, active), plus Longbridge for `gpui-component`, though GPUI's API serves Zed first. |

---

## 3. Deep Dive: How Anomaly Built `rune` and `opencode-rune`

Understanding *why* Anomaly built Rune from scratch explains both why it looks so compelling on Hacker News and why copying the decision blindly would be a strategic trap for Sage.

### 3.1 Anomaly's Problem Statement vs. Sage's Problem Statement

OpenCode's desktop app has already migrated twice. It **first shipped on Tauri**, then moved to **Electron** — the reasons reported were WebKit rendering performance and style inconsistency on macOS/Linux, plus fragile spawning of the bundled `opencode serve` sidecar (especially on Windows) — and is now being rewritten natively on Rune (`opencode-rune`). Electron bundles Chromium + Node.js and pays roughly 150–400 MB idle RAM and ~150 MB installer bloat for what is mainly a streaming **Agent chat + diff viewer + terminal** client. Moving from Electron to Rust+Rune yields dramatic headline wins because Electron starts with a massive baseline penalty, and OpenCode did **not** have to migrate a full dual-mode CodeMirror IDE or a ~27k-prod-LOC WebView2/CDP browser subsystem (`src-tauri/src/browser/` + `crates/sage-browser`).

> [!NOTE]
> Pass 2 correction: Pass 1 described OpenCode's original desktop app as Electron-based. It was Tauri-based first. That matters here, because a direct peer **left Tauri over WebKit divergence**, which is the same risk Option A carries on macOS.

Sage, by contrast:
- **Never used Electron.** Sage is already on **Tauri 2** (`sage.exe` = **39.89 MiB** release binary, zero bundled Chromium, zero bundled Node.js).
- **Already wrote its entire durable core in Rust** (`crates/` = 216.7k prod lines, SQLite WAL, native Git CLI, native workspace watcher, native out-of-process harness containment, native ConPTY/Unix PTY).
- **Explicitly commits to Editor Mode** (`AGENTS.md`): full code editing, Explorer, Search & Replace, Source Control, Syntax Outline, and shared File/Diff/Preview resources.

### 3.2 Rune's Genuine Engineering Breakthroughs

Credit where it is overwhelmingly due — Anomaly's engineering on `anomalyco/rune` and `anomalyco/opencode-rune` is legitimately impressive:

1. **Purpose-Built GPU Primitives (`rune-wgpu` + `Windfoil`/`Slug`):** Rather than pulling in Skia (huge C++ dependency), Rune renders UI chrome via a single-instanced 128-byte uber-quad SDF shader (squircles, borders, analytic Gaussian shadows, gradients, soft clips) and renders glyphs directly from GPU vector outlines (`Windfoil` / `Slug` alongside R8/LCD modes) on top of **`Parley` + `HarfRust` + `skrifa` + `fontique`**. Text remains razor-sharp during zoom and render-thread analytic spring animations.
2. **Agent-First Headless Runtime (`rune-headless` / `--snap`):** This is the single most forward-looking idea in the Rune ecosystem. Because Rune owns the entire layout, clock, event loop, and `wgpu` surface, any Rune app can run **completely windowless**:
   - Render deterministic PNG screenshots of any state or viewport width without fighting OS window managers, DPI scaling, or stolen focus.
   - Dump the live semantic element tree (aligned with `AccessKit`).
   - Drive targeted keyed elements via scripted JSON input and step a **virtual clock** (e.g., 50 ms increments) to test spring animations, hover states, and transitions deterministically.
   - Mock OS file pickers cleanly via `FileDialogs::scripted(...)`.
3. **Zero-Chromium-at-Startup Lazy CEF Sidecar (`apps/browser-engine`):** Instead of paying Chromium's memory and startup tax for users who only chat and inspect diffs, `opencode-rune` lazily fetches an isolated CEF runtime (~127–142 MB per target, NTFS hard-linked on Windows) only when the user explicitly opens the browser pane.
4. **Embedded `libghostty-vt` Terminal:** Uses Ghostty's standalone zero-dependency VT parser + state machine paired with ConPTY on Windows, delivering Kitty keyboard protocol, reflow, and fast scrollback without an embedded JS terminal canvas.
5. **`--!strict` Luau Plugins with `--plugin-hot`:** Because Rust UI compile-link loops kill visual polish velocity, Anomaly embedded a Luau VM (`rune-luau`) so UI panels and extensions can hot-reload in ~0 ms without invoking `rustc`.

### 3.3 The Hidden Costs & Gaps Inside `opencode-rune`'s Stack (for Sage)

When mapped against Sage's actual product requirements, five serious gaps emerge:

| Capability Sage Ships Today | `opencode-rune` Equivalent | Honest Gap Analysis for Sage |
|---|---|---|
| **Full CodeMirror 6 Editor** (`src/features/files/editor/`: 595k-line files in 139.7 ms, 7 language packages, box select, regex find/replace worker, Git gutter + revert, Go to Line, mixed-EOL viewer; no LSP) | `opencode-code-view` (virtualized code/diff viewer) + `rune-edit` (`TextEdit` rich composer) | **Severe gap.** `rune-edit` is still iterating past initial backing structures toward advanced rope/sum-tree editing. Sage would either downgrade Editor Mode drastically or spend **4–6+ engineering months** building and debugging a custom Rust rope+Tree-sitter code editor. |
| **Deep In-App Browser** (`crates/sage-browser` + `src-tauri/src/browser/`: CDP agent control, AES-256-GCM password vault + Windows Hello, downloads, history, pinned apps, device emulation toolbar, Inspect/Annotate element picker, virtual tab pool) | Lazy CEF sidecar (`apps/browser-engine`, ~127–142 MB download) | **Severe migration & policy gap.** Porting `src-tauri/src/browser/` (12,253 prod / 19,311 total LOC) from WebView2 COM to CEF + GPU texture/child-window compositing is a multi-month native project. Note that Sage's deep browser exists **only on Windows** today, so on macOS a CEF engine would be a capability gain, not just a port. Downloading ~135 MB of Chromium binaries also conflicts with Sage's "never bundles … Chromium" rule (`docs/architecture.md:72`) for every user who opens Preview or a Pinned App (whether a lazy, opt-in download counts as "bundling" is an owner call). |
| **Sandboxed Interactive HTML Artifacts** (`ArtifactHtmlView.tsx` sandboxed `<iframe>`) | Requires booting the lazy CEF sidecar | In Tauri 2, sandboxed HTML artifacts cost ~0 extra binary size and reuse the existing WebView engine. In Rune/GPUI, opening a single HTML artifact forces the 135 MB CEF sidecar download and process launch. |
| **Mermaid Diagrams** (`mermaid 12.4`, SVG export, zoom/pan) | `rune-mermaid` (`feature = "mermaid"`) | Promising for flowcharts/sequence diagrams, but Sage supports the full Mermaid 12.x grammar surface; partial diagram coverage becomes a user-facing regression. |
| **Integrated PTY Terminal** (`xterm.js 6.0` + pure-Rust ConPTY/Unix PTY) | `libghostty-vt` + ConPTY | Adds a **version-pinned Zig** toolchain to Windows, macOS, Linux, and CI builds; on Windows MSVC it also forces shipping `ghostty-vt.dll`, because the static library does not link with `link.exe`. This raises contributor friction and release-engineering risk. |
| **Headless Visual Agent Testing** | `rune-headless` (`--snap`, element tree, virtual clock) | **Genuinely superior to Sage's current loop**, *but* Sage can capture a meaningful share of this benefit on Tauri/Chromium with a headless CDP snapshot driver over the `npm run dev` real-backend loop, without rewriting 160k LOC of UI (see Section 7). Pass 1 put that share at ~80%; Pass 2 considers the figure unmeasured and optimistic (Section 10). |
| **Hot-Reload UI Iteration** | Luau (`--plugin-hot`) for plugins; full `rustc` rebuild for core Rust UI | Splitting Sage's UI between compiled Rust and Luau scripts recreates a two-language FFI boundary — arguably *worse* DX than Sage's single-language React/TypeScript + Vite HMR (<200 ms) with strict TS 6.0 checking. |

---

## 4. Exact Sage Carry-Over vs. Rewrite Inventory (Code-Verified)

Figures below were measured at HEAD `b9e6a7ba8` (2026-12-10) using the repository's own `scripts/line-count-ratchet.mjs` classification: non-empty lines, generated files skipped, and inline `#[cfg(test)]` items counted as test. Per-directory splits come from a scratch script that reuses that module's exported classifier. `scripts/line-count-baseline.json` is a ratchet **ceiling snapshot** from 2026-12-08 and already trails HEAD by +12,338 prod lines, so it is not quoted as current.

### 4.1 High-Level Codebase Split

| Area | Production LOC | Test LOC | Migration Fate (Rune or GPUI) |
|---|---:|---:|---|
| **`crates/` (24 domain/engine crates, excl. dev bridge)** | **215,938** | **223,170** | **100% CARRY OVER UNTOUCHED** (zero Tauri/wry/tao deps, enforced by CI) |
| **`crates/sage-dev-bridge`** | **739** | **836** | **Replace / Retarget** (dev browser bridge for Playwright/WebView loop) |
| **`src-tauri/src/` — portable Rust** (`editor/`, `editor_runtime/`, `harnesses/`, `harness_discovery/`, `user_terminal/`, `workbench/`, plus root `editor.rs`, `harnesses.rs`, `project_registry.rs`, `settings_store.rs`, `user_terminal.rs`) | **~6,030** | **~7,800** | **Carry over after extraction** into `crates/`. `editor/`, `harnesses/`, `harness_discovery/`, and `workbench/` have 0 Tauri references; `editor_runtime/` and `user_terminal/` contain Tauri IPC glue that must be split out first. |
| **`src-tauri/src/commands/`** (290 `#[tauri::command]` endpoints) | **15,310** | **18,018** | **DELETE / REPLACE** — replaced by direct in-process Rust calls from a native UI (a binding/view-model layer is still needed, so "delete" overstates the saving) |
| **`src-tauri/src/browser/`** (WebView2 COM, CDP bridge, residency, downloads, popups, passwords) | **12,253** | **7,058** | **REWRITE** for CEF sidecar or raw `wry`/HWND embedding |
| **`src-tauri/src/` — shell/window/OS glue** (`window/`, `notifications/`, `voice_input/`, `startup/`, `acp/` emitter, `state`, `dev_bridge/`, remaining crate-root files) | **~10,050** | **~7,240** | **REWRITE / ADAPT** to Rune/GPUI windowing, event loop, dialogs |
| **`src/` Frontend TypeScript & TSX** (~1,030 prod files) | **136,257** | **167,882** | **REWRITE**. IPC DTO decoders and `ports/` mirroring disappear, but stateful projection logic in `domain/` (for example `domain/acp/acpProjection.ts`) has to be re-implemented in Rust, not deleted. |
| **`src/` Frontend CSS** (117 files) | **24,174** | **0** | **100% REWRITE** into Rust theme tokens & layout builders |
| **`tests/ui/` Playwright UI suite** (201 files) | **0** | **37,584** | **REWRITE** into `rune-headless` / `#[gpui::test]` suites, though the specs remain usable as an executable behavior inventory |
| **`scripts/` policy/budget/wire tooling** | **19,114** | **13,193** | **~60% Rewrite / Retire** (CSS policies, bundle budgets, depcruise/knip retire; Rust layering & `harness-wire` survive) |
| **TOTAL REPO** | **439,864** | **482,779** | **~51% of prod LOC (~222.7k: crates + extractable `src-tauri` modules) carries over; ~42% (~182.7k: `src/` + browser host + shell glue) must be rewritten; `commands/` (15.3k) is replaced by an in-process binding layer; ~205k UI/Playwright test LOC must be rewritten or re-targeted** |

### 4.2 Crate-by-Crate Carry-Over Proof (`crates/`)

`scripts/cargo-layering-policy.mjs` (`isForbiddenTauriStackCrate`, defined at lines 152–157 and applied at lines 182 and 261) verifies on every `npm run check` that **no crate under `crates/` has any direct or transitive dependency on `tauri*`, `wry`, or `tao`**; `deny.toml` `[bans]` wrappers (lines 46–52) enforce the same wall in `cargo deny`.

| Layer | Crates | Total `.rs` LOC (`src/` + `tests/`) | UI-Toolkit Coupled? | Notes |
|---|---|---:|---|---|
| **L0 Foundations** | `sage-core`, `sage-process` | 2,170 | **No** | Error types, limits, Win32 Job Objects / Unix process groups. |
| **L1 Protocol & Infra** | `sage-acp-protocol`, `sage-db`, `sage-domain`, `sage-workspace`, `sage-workspace-notify`, `sage-git`, `sage-images`, `sage-voice`, `sage-project`, `sage-resource-monitor` | 55,917 | **No** | SQLite WAL, system Git CLI, 200k-capped walks, offline Parakeet voice, `sysinfo` telemetry. |
| **L2 Engine Core** | `sage-acp-core` | 39,880 | **No** | Adapter contract, host intents, harness discovery. |
| **L3 Store & Bindings** | `sage-acp-store`, `sage-workbench-store`, `sage-binding-claude`, `sage-binding-codex`, `sage-binding-pi`, `sage-binding-acp` | 180,662 | **No** | All SQLite persistence & all 4 harness binding families. |
| **L4 Session Runtime** | `sage-acp-runtime` | 56,452 | **No** | Pumps, journal, process driver, runtime host, turn workspace. |
| **L5 Service & Browser** | `sage-acp-service`, `sage-browser` | 96,246 | **No** *(narrow trait seams)* | `sage-browser` has **0** `tauri`/`wry`/`tao`/`webview2-com` deps (only 1 error string `"CoreWebView2 failed"` in `crates/sage-browser/src/error.rs:87`). All CDP logic (`CdpPort`, `DiagnosticRings`, password vault, downloads, history, permissions) is reusable behind a new implementation of the existing `CdpTransport` trait (`crates/sage-browser/src/devtools/transport.rs:28`). It does use the `windows`/`windows-sys` crates (file system, named pipes for the browser MCP host, security, clipboard), behind `cfg(windows)`. |
| **L5 Dev Bridge** | `sage-dev-bridge` | 1,575 (739 prod + 836 test) | **Web-bridge specific** | Feature-gated (`browser-bridge`) debug bridge; only used for web dev loop. |
| **Dev/Fixture** | `sage-test-support`, `sage-test-fixtures` | 7,781 | **No** | Adversarial ACP fixture engine; 100% portable. |

### 4.3 Frontend Rewrite Surface Breakdown (`src/` Production LOC)

What actually lives inside the **160,431 prod LOC** (`src/` TS/TSX + CSS) that a Rust GPU migration must rebuild:

| Frontend Area | Prod Files | Prod LOC (TS/TSX/CSS) | Equivalent Effort in Rune / GPUI |
|---|---:|---:|---|
| `src/features/chat/` | 354 | **48,774** | **Extreme:** Virtualized streaming transcript, Markdown + code blocks, tool cards, subagent trees, Overview card, composer (`/` commands, `@` mentions, image paste/drop, voice dictation, queued prompts, steering, permission/elicitation cards, usage rings, 2-chat split). |
| `src/shell/` | 165 | **26,295** | **Very High:** Agent/Editor two-mode shell, TitleBar, icon rails, resizable sidebars, TabStrip + overflow picker, Editor Review Bar + floating/docked/pill `EditorChatPopover`, TerminalDock. |
| `src/features/files/` | 109 | **14,198** | **Extreme (Hardest Gap):** CodeMirror 6 host, 7 syntax languages, regex Find & Replace, Go to Line/Definition, Git gutter + revert peek, Explorer file tree, conflict banner, image preview. |
| `src/styles/` | 46 | **12,492** | **High:** Complete Sage Dark & Sage Light mineral-sage design token system, typography scale, contrast/focus rings, responsive layout rules. |
| `src/features/browser/` | 62 | **8,531** | **High:** Multi-tab browser chrome, address bar, History page, Downloads panel, Device emulation toolbar, Inspect/Annotate element chips, Pinned Apps sidebar. |
| `src/features/settings/` | 52 | **7,557** | **Medium-High:** Searchable unified Settings (Agent modal + Editor tab hosts), Appearance customizer, Harnesses cards, Voice model manager, Resource Monitor timeline, Password Vault UI. |
| `src/features/artifacts/` | 30 | **4,966** | **High:** Live-writing editorial Markdown canvas, ToC, zoom, Mermaid diagram view + export, sandboxed HTML artifact viewer, inline selection annotations. |
| `src/features/diff/` | 17 | **3,655** | **Medium:** Virtualized stacked `Changes` lens, split/unified diff viewer, inline review comments. (Rune's `rune_kit::diff` helps here.) |
| `src/features/search/` | 19 | **3,008** | **Medium:** Debounced workspace search, folder filters, whole-word/regex Replace preview + confirm. |
| `src/features/{git,harness,preview,project,chatSearch,quickOpen,outline}` | 80 | **9,427** | **Medium:** SCM staging/branch picker, harness sign-in/config drawers, Quick Open (`Ctrl+P`), Command Palette (`Ctrl+Shift+P`), Chat Search (`Ctrl+K`), Syntax Outline tree. |
| `src/ui/` | 46 | **4,259** | **Medium:** Shared accessible primitives (popovers, listboxes, menus, tooltips, dialogs, splitters). Partially covered by `rune-kit` or `gpui-component`. |
| `src/{app,domain,ports,services,shared,devBridge}` | 161 | **17,119** | **Partly eliminated, partly moved:** direct in-process Rust calls remove IPC decoders, `ports/`, and redundant TS DTO mirroring, but stateful projection and reducer logic (e.g. `domain/acp/acpProjection.ts`) must be re-implemented in Rust. Pass 1's "~70% eliminated" figure is unmeasured. |

---

## 5. Multi-Harness Maintainability & Bug-Whack-a-Mole Analysis

The owner's core anxiety is completely valid: maintaining **Claude Code + Codex + Antigravity + Pi + OpenCode/Custom ACP** across rapid upstream CLI releases creates exhausting bug whack-a-mole. The critical architectural question is: **Does migrating the UI to Rune or GPUI fix this?**

### 5.1 Where Cross-Harness Bugs Actually Originate

Reading `docs/harness-render-contract.md` and `crates/sage-binding-*` suggests that cross-harness bugs fall into **four buckets**. The shares below are Pass 1 estimates; no bug tracker data backs them (see the Pass 2 check after the table):

| Bug Bucket | Pass 1 Est. Share (unmeasured) | Lives In | Fixed by Rune / GPUI? |
|---|---:|---|---|
| **1. Upstream CLI wire drift & protocol quirks** (renamed JSON fields, changed turn-end signals, new approval/elicitation shapes, thinking/text block close ordering, 429 usage schemas, CLI auth changes) | **~60%** | `crates/sage-binding-{claude,codex,pi,acp}` + `crates/sage-acp-runtime` | **NO (0% impact).** Identical Rust crates run behind both UIs. |
| **2. Process lifecycle, cancellation & recovery races** (mid-turn stop, steer echo suppression, EOF unfinished reply draining, crash recovery, ConPTY/stdio buffering) | **~20%** | `crates/sage-acp-runtime` + `crates/sage-acp-store` | **NO (0% impact).** Pure Rust runtime state machine. |
| **3. Rust ↔ TypeScript IPC & projection boundary drift** (optional field mismatch, DTO decoder rejection, stale Zustand projection cache, event coalescing races) | **~12%** | `src-tauri/src/commands/` + `src/domain/acp/acpProjection.ts` + `src/features/chat/acp/` | **YES — partially eliminated** by direct Rust calls, **but** the DTO-shape half is equally solvable on Tauri 2 via **Rust-to-TS type/client codegen** (Pass 1 est. ~2 weeks). |
| **4. Chat transcript / composer UI rendering glitches** (scroll anchor jump during streaming, popover clipping, focus theft, CSS layout overflow) | **~8%** | `src/features/chat/` + `src/shell/` | **Net NEGATIVE for 12+ months.** Rewriting 44k LOC of chat TS/TSX (48.8k with CSS) swaps well-understood CSS/DOM bugs for new GPU text selection, scroll-momentum, IME, and upstream Rune/GPUI bugs. |

> [!WARNING]
> **Pass 2 empirical check (path heuristic, not a bug taxonomy).** Of 2,541 non-merge commits since the repository's first commit (2026-07-31), 448 have subjects matching `fix|bug|regress`. Classified by the production paths they touch (test files excluded): **157 touch frontend UI** (`src/{features,shell,ui,styles,app}` excluding `chat/acp`), **128 touch harness/runtime crates** (`sage-binding-*`, `sage-acp-*`, `src-tauri/src/{acp,harness*}`), **85 touch the IPC/projection boundary** (`src-tauri/src/commands`, `src/{domain,ports,services}`, `src/features/chat/acp`), and **23 touch the browser host**. Buckets overlap. Frontend-UI-only fixes (144) outnumber harness-backend-only fixes (115). Bucket 4 is therefore nowhere near ~8% of maintenance effort, and Bucket 3 is material. Reproduce by classifying `git log --no-merges --name-only` output with the path globs above, at HEAD `b9e6a7ba8`.

### 5.2 What *Actually* Stops Harness Whack-a-Mole

Sage **already built much of the cure**: `scripts/harness-wire/` (`upgrade.mjs`, `contract.mjs`, `capture.mjs`, `shape.mjs`, `codegen.mjs`), the weekly `.github/workflows/harness-protocol.yml` drift job, and the parity suite in `crates/sage-acp-service/src/tests/render_parity.rs` (plus `crates/sage-acp-service/tests/wire_parity_tests.rs`). Completing that investment is likely to reduce harness regressions far more than any UI framework rewrite:

1. **Extend the Existing Harness Drift CI:** `.github/workflows/harness-protocol.yml` already runs `node scripts/harness-wire/upgrade.mjs` every Monday (05:41 UTC) against the newest published Claude Code, Codex, and Pi releases. It compares them with the checked contracts under `src-tauri/tests/fixtures/harness-contracts/` and opens, updates, or closes a tracking issue on drift. `scripts/harness-wire/codegen.mjs` already regenerates exhaustive Rust wire enums in `crates/sage-acp-protocol/src/wire/`, and `npm run check:policy` gates that with `--check`. **The remaining gaps:** daily (not weekly) cadence, and contract coverage for ACP-launched harnesses (Antigravity `agy acp`, OpenCode, Custom ACP), which have no `*.contract.mjs` today.
2. **Collapse Custom Bindings onto Standard ACP Over Time:** Notice in `docs/harness-render-contract.md` that both Claude (ACP) and Antigravity (`agy acp`) already share `StandardAcpRuntime` and `standard_acp/translator`. Every vendor that supports ACP reduces per-harness translator surface area from ~10–20k prod LOC (`sage-binding-codex` is 19.3k prod / 40.6k total LOC) down to a thin declarative profile.
3. **Rust → TypeScript Contract Generation:** Replace hand-maintained TS DTO decoders and 290 manual IPC bindings with build-time generated TypeScript types + typed command stubs emitted directly from Rust (`ts-rs` or a tiny workspace schema emitter checked by `npm run check:policy`). That removes the DTO-shape half of Bucket #3 while staying on Tauri 2. Stateful projection drift (cache staleness, event coalescing) is not a type problem and remains (see Section 10).
4. **Enforce `render_parity.rs` + Live Transcript State Matrix:** Keep expanding the canonical parity suite for multi-turn streaming, mid-turn steering, cancellation races, and quota notices so regressions cannot slip past CI.

---

## 6. Resource Footprint, Performance & Laptop Battery Analysis

An honest comparison must separate **marketing benchmarks (Electron vs. Rust)** from **Sage's actual Tauri 2 baseline vs. GPU-native realities**.

| Metric | Sage Today (Tauri 2 + WebView2) | Anomaly Rune (`wgpu` + Lazy CEF) | Zed GPUI (`DX11/Metal` + `wry`/CEF) |
|---|---|---|---|
| **Release Binary / Installer Size** | **`sage.exe` = 39.89 MiB** (`docs/performance/rust-audit-evidence.md`); NSIS LZMA installer ~15–20 MB. Zero bundled Chromium. | Core Rust binary ~25–45 MiB (`wgpu` + shaders + `Parley`/fonts + `libghostty-vt` + Sage crates). **+127–142 MB lazy download** the first time Browser or HTML Artifact opens. | Core Rust binary ~30–50 MiB. **+0 MB** if using OS `wry`/WebView2; **+130 MB** if using lazy CEF. |
| **Cold Startup to Interactive** | ~350–700 ms est. (WebView2 warm-start + 95.0 kB gzip initial closure). | **~80–200 ms** (native GPU init, no browser bootstrap). Clearly faster. | **~100–250 ms** (native GPU init). Clearly faster. |
| **Idle RAM (Agent Mode, No Browser Tab)** | **~140–240 MB** total across `sage.exe` + WebView2 browser/renderer/GPU processes. | **~35–75 MB** (huge win over Tauri when Browser pane is never opened!). | **~45–90 MB** (huge win when Browser pane is never opened). |
| **Active RAM (Agent + Editor + 1–2 Browser Tabs)** | **~350–650 MB** (main WebView2 + child WebView2 tabs; background tabs frozen via CDP `Page.setWebLifecycleState` + `memory_target`). | **~300–550 MB** once lazy CEF sidecar launches (CEF spawns full Chromium browser + GPU + renderer processes, eliminating most of the RAM gap!). | **~320–600 MB** once `wry`/WebView2 or CEF launches. |
| **Peak Chat/Editor Latency** | **Measured in headless Playwright Chromium against the `ui-fixture` harness (not live WebView2):** 34.4 ms P95 chat switch, 17.5 ms P95 input-to-paint, 0.033 commits/scroll frame, 595k-line file mount in 139.7 ms (`docs/performance/measured-budgets.json`). The same run records a ~38 ms P95 editor scroll *step* in the 150-step wheel test. | **<8.3 ms (120 Hz)** frame times on GPU; instant virtualized scrolling and spring animations. | **<8.3 ms (120 Hz)** frame times; Zed-class typing latency (<10 ms). |
| **GPU VRAM & Laptop Battery** | **Very good at idle:** OS WebView2 compositor sleeps cleanly with 0% GPU when idle; shares OS browser compositor cache. | **Watch carefully:** Dedicated `wgpu`/DX12 device + swapchain + glyph/SDF buffers consume **~30–100 MB VRAM** per window. Must aggressively pause render loop on idle (no continuous repaint) and avoid forcing discrete dGPU wakeups on hybrid Optimus/MacBook laptops! | **Same caveat:** Dedicated DX11/Metal context + texture atlases consume VRAM; any GPU-native shell must engineer explicit idle frame pacing and integrated-GPU preference to protect laptop battery. |

> [!IMPORTANT]
> **Pass 2 caveat & Live Akaza update (2026-12-10):** The estimates above preceded live desktop profiling. A subsequent live 5-chat, 4-harness dogfooding run of `sage.exe` (`b9e6a7ba8`) on Akaza supplied real Windows desktop numbers — **`371.4 MB` total Private bytes (`25.1 MB` Rust host + `346.3 MB` WebView2, including `186.0 MB` GPU process)** and **`3,543 ms` cold start (`FirstPaint`/`FirstInteractive`)** — confirming that WebView2 accounts for **93.2%** of live RAM and cold start is roughly 5–10× slower than Pass 1's ~350–700 ms estimate (3,543 / 700 ≈ 5.1; 3,543 / 350 ≈ 10.1). See Section 11.2 for full details. Rune and GPUI columns remain extrapolations until the Phase 2 GPUI spike measures live RSS/VRAM/cold-start directly.

**Key takeaway:** Rune/GPUI deliver a **real, undeniable 2×–4× idle RAM and startup win** when the user stays purely in Chat + Diff + Terminal. However, the moment a user opens Sage's in-app Browser, Pinned Apps, or an interactive HTML Artifact, **both** architectures pay Chromium's multi-process RAM bill — and Tauri 2's WebView2 actually shares OS-level Edge/WebView2 binaries on disk (0 MB extra download) and sleeps cleanly on hybrid laptop GPUs.

---

## 7. Headless Agent Visual Verification: Rune vs. Sage Today

One of the strongest technical arguments for Rune is **autonomous coding-agent self-verification**:

- **How Rune (`rune-headless`) works:** Run a single native binary command (`--snap` / headless harness) -> zero OS window -> inject deterministic JSON clicks/keystrokes -> step virtual clock 50 ms -> dump PNG + AccessKit element tree in **hundreds of milliseconds**. Works identically in headless Linux CI, SSH sessions, and Windows background agents without stealing desktop focus.
- **How Sage works today (`AGENTS.md`):**
  1. Fast unit/component checks (`Vitest` + JSDOM) — fast, but cannot detect CSS clipping, overflow, contrast, or layout bugs.
  2. Playwright UI suite (`npm run test:ui`, 37.6k LOC) — runs against `tests/ui/simulator` (`--mode ui-fixture`), which is explicitly a test fixture and **does not count as a live backend check**.
  3. Live desktop verification (`npm run dev -- --port <port>` or launching `sage.exe` + `agent-desktop` UIA / browser screenshots) — real and trustworthy, **but** requires a headed Windows desktop session, takes 10–30+ seconds per loop, and can flake on window focus or DPI differences.

**Brutally honest assessment:** Rune's `rune-headless` loop is **5×–10× faster and far cleaner** than launching headed `sage.exe` + UIA automation. **HOWEVER**, you do **not** need to rewrite 160k LOC of React/CSS into Rust to get a much better agent verification loop.

Because Sage **already has `crates/sage-dev-bridge` and `npm run dev` (the real UI against the real debug backend over a localhost bridge)**, Sage can build a **~1-week `scripts/agent-snap.mjs` tool** (Pass 1 estimate) that:
1. Boots the **real Rust debug backend** the way `npm run dev` already does: `scripts/dev-live.mjs` runs `tauri dev --features browser-bridge` against a throwaway profile kept outside the checkout, with zero simulator mocks. Caveats: `npm run dev` refuses to run on macOS today, and a cold start includes a debug `cargo` build.
2. Attaches **headless Chromium via Playwright/CDP** (already installed in `devDependencies`: `@playwright/test 1.62.1`).
3. Executes a declarative JSON scenario (click, hover, open popover, toggle Dark/Light, resize to desktop `1440×900` and narrow `760×700`), checks `scrollWidth <= clientWidth` / clipping / contrast / ARIA tree automatically, and writes PNGs + AXTree JSON to disk in **~2–4 seconds per scenario once the backend is warm**, with zero OS window focus disruption.
4. Reserves headed `sage.exe` only for true native-only tickets (`needs-real-app-test`: WebView2 child browser, native dialogs, Windows Hello, Win32 titlebar).

Pass 1 estimated this captures **~80–85% of Rune's autonomous-agent verification advantage in ~1 week** instead of 12+ months. Pass 2 regards that share as unmeasured: headless Chromium does not exercise WebView2 host integration (child webviews, HWND airspace, DPI, IME, custom protocols) or WKWebView at all (Section 10).

---

## 8. Phased Migration Effort, Build DX & Risk Matrix

### 8.1 Realistic Effort Estimate (If Pursuing a Full Migration)

Assuming 1–2 senior Rust engineers heavily assisted by coding agents, preserving Sage's full `AGENTS.md` product invariants (two-mode Agent/Editor, 2-chat split, CodeMirror-parity Editor, full in-app Browser, accessibility, Dark/Light themes, Windows + macOS, the two platforms Sage packages today). These estimates are calibrated to human-paced delivery; Section 10 discusses how this repository's agent-driven velocity changes the picture:

| Phase | Scope | Option B (Rune) Est. | Option C (GPUI) Est. | Primary Bottleneck |
|---|---|---:|---:|---|
| **Phase 0: Crate Finish** | Extract the remaining ~6k prod LOC of portable Rust out of `src-tauri/src/` (`editor/`, `editor_runtime/`, `harnesses/`, `user_terminal/` core, `workbench/`, root registry/settings modules) into `crates/`. | 2–3 wks | 2–3 wks | Clean refactor (beneficial even under Option A!). |
| **Phase 1: Shell Spike & Proof** | Window chrome, Win32 DX12/DX11 live-resize, IME, AccessKit, Dark/Light token system, native dialogs/notifications, direct `sage-acp-service` binding. | 4–6 wks | 4–6 wks | Windows DX12/DX11 quirks, HiDPI, native titlebar/drag regions. |
| **Phase 2: Agent Mode MVP** | Left project/chat rail, virtualized streaming transcript, Markdown + `rune-mermaid`, tool/subagent cards, composer (`/`, `@`, paste, voice, steering, approvals), 2-chat split, right-pane `Changes` diff lens. | 10–14 wks | 12–16 wks | Rebuilding 48k LOC of nuanced chat/composer state & streaming UX. |
| **Phase 3: Editor Mode & Terminal** | File tree, Search & Replace, Source Control, Syntax Outline, TabStrip + overflow, Editor Review Bar + floating/docked/pill popover, PTY terminal (`libghostty-vt` or `alacritty_terminal`), **Code Editor**. | **14–22 wks** | **10–14 wks** | **Rune:** No CodeMirror-class editor crate (build rope+Tree-sitter editor from scratch) + Zig toolchain for Ghostty. **GPUI:** `gpui-component` editor exists (it even has LSP hooks Sage lacks today), but still needs Sage's workflows + diff/review parity. |
| **Phase 4: In-App Browser & Artifacts** | Port `src-tauri/src/browser/` (12.3k prod / 19.3k total LOC) to lazy CEF sidecar (or `wry` child HWND), CDP bridge, password vault/Hello, downloads, history, device toolbar, Inspect/Annotate, sandboxed HTML artifacts. | **10–16 wks** | **10–16 wks** | CEF C-API + offscreen/composited texture plumbing + cross-OS packaging (or `wry` Z-order/airspace hacks). |
| **Phase 5: Parity, A11y, Tests & Hardening** | Rewrite ~205k LOC of UI/Playwright tests, Settings (all pages), Windows/macOS QA, battery/VRAM profiling, release installers. | 8–12 wks | 8–12 wks | Long tail of desktop polish (copy/paste, drag-drop, CJK IME, screen readers, keyboard traps). |
| **TOTAL (Full Parity)** | Complete replacement of Tauri 2 shell + frontend | **~11–18 months** | **~10–16 months** | Opportunity cost: **~1+ year of frozen product differentiation** while chasing parity with what Sage already ships. |

### 8.2 Rust UI Build Time & Contributor Accessibility Reality Check

Sage's Cargo workspace already has **26 members / ~260k prod Rust LOC** (43,642 in `src-tauri/src` + 216,677 in `crates/`). Adding a full GPU UI crate graph (`wgpu` + `naga` + `Parley` + `Taffy` + `tree-sitter` + ~100k LOC of Rust UI views):
- **Incremental UI edit cycle:** Shifts from **<200 ms (Vite HMR)** to an estimated **~8–30+ seconds** (`rustc` codegen + Windows `link.exe`/`lld-link` on a huge binary) — unless you split UI into Luau scripts (Option B), which introduces a second dynamically/gradually typed language and FFI glue.
- **Contributor pool:** React + TypeScript + CSS contributors (and LLM coding agents' training data!) are **orders of magnitude deeper** than pre-release `anomalyco/rune` or `gpui` builders. Coding agents today write idiomatic React/CSS/CodeMirror on the first try; against a rapidly shifting pre-1.0 `dev`-branch Rust UI crate, agents hallucinate stale builder APIs constantly unless pinned docs/examples are continuously curated.

### 8.3 Risk Matrix

| Risk | Option A (Tauri 2 Simplified) | Option B (Anomaly Rune) | Option C (Zed GPUI) |
|---|---|---|---|
| **Upstream breaking-change churn / abandonment** | **Low** (Tauri 2, React 19, CM6 are industry standards) | **Very High** (pre-release `dev`-branch git rev pinning plus `[patch.crates-io]` forks of `winit`/`wgpu-hal`/`parley`/`accesskit_*`, currently rejected by Sage's `deny.toml`; small Anomaly team; MIT forkability helps only if Sage wants to maintain a GPU UI engine!) | **Medium-High** (pre-1.0 standalone crate; Zed drives roadmap; GPL-3.0 lock on Zed's `editor`) |
| **Windows graphics / driver / resize regressions** | **Low** (Chromium/WebView2 team absorbs GPU driver bugs across millions of PCs) | **High** (DX12 swapchain resize, NVIDIA/AMD/Intel driver quirks, hybrid GPU battery) | **Medium** (DX11 is safer than custom DX12, still owns GPU driver surface) |
| **Cross-OS UI rendering divergence (Win vs. macOS vs. Linux)** | **Medium-High** (WebView2 Chromium vs. WKWebView WebKit — Option A's biggest genuine weakness; already visible as Windows-only deep browser features and no macOS `npm run dev`) | **Low** (identical GPU renderer everywhere) | **Low** (identical GPU renderer everywhere) |
| **Product velocity stall (rewrite trap)** | **Low** | **Critical** (11–18 months rebuilding existing features) | **Critical** (10–16 months rebuilding existing features) |
| **Feature regression in Editor Mode & In-App Browser** | **None** | **Critical** (no CM6-class editor; CEF port risk) | **High** (`gpui-component` editor gap; `wry` airspace/CEF risk) |

---

## 9. Strategic Recommendation: Option A+ ("Tauri 2 Simplified + Steal Anomaly's Best Patterns + Preserve the Escape Hatch")

### 9.1 Recommended Immediate Roadmap (Next 4–8 Weeks, Zero Rewrite Risk)

Instead of burning a year rewriting Sage's UI on a pre-release framework, execute **five high-leverage upgrades** that directly solve the real pains motivating this evaluation:

1. **Eliminate Rust ↔ TS IPC Friction via Codegen (1–2 weeks):**
   Generate TypeScript DTOs and typed invoke wrappers directly from Rust structs (`ts-rs` or a zero-dep workspace generator validated by `scripts/check-policy.mjs`). Shrink `src-tauri/src/commands/` and replace redundant hand-written decoders in `src/domain/` with generated validators, not bare types, so IPC input is still checked at runtime.
2. **Adopt Anomaly's Autonomous Verification Pattern Without Leaving Tauri (1 week):**
   Build `scripts/agent-snap.mjs` on top of the `npm run dev` real-backend loop (`crates/sage-dev-bridge`) + headless Playwright/CDP: deterministic desktop + narrow screenshots, AXTree dump, overflow/clipping assertions, and Dark/Light theme checks in ~2–4 seconds per warm scenario with zero OS window disruption.
3. **Extend Existing Harness Drift Protection (days, not weeks):**
   `.github/workflows/harness-protocol.yml` already runs `scripts/harness-wire/upgrade.mjs` weekly for Claude Code, Codex, and Pi and files tracking issues. Move it to a daily cadence and add contract capture for ACP-launched harnesses (Antigravity, OpenCode, Custom ACP).
4. **Keep Shrinking the `src-tauri/` Shell (2–3 weeks, incremental):**
   Finish extracting the remaining portable Rust (~6k prod LOC) out of `src-tauri/src/` (`editor/`, `editor_runtime/` core, `harnesses/`, `harness_discovery/`, root `project_registry.rs`/`settings_store.rs`, `user_terminal/` PTY core, `workbench/`) into `crates/`. Target: `src-tauri/src/` holds **only** thin IPC routing, native window/OS glue, and WebView2 browser hosting.
5. **Tighten Idle WebView2 Resource Discipline (ongoing):**
   Keep zero child browser WebView2 instances allocated until first Browser/Preview/HTML-artifact open, expand `memory_target` + frozen lifecycle trims on idle, and audit any remaining startup/memory leaks via `sage-resource-monitor`.

### 9.2 Objective Re-Evaluation Trigger (When to Revisit Rune or GPUI)

Re-open the native GPU UI decision **only if ALL four trigger conditions are met** (re-check in **12–18 months**):

1. **Upstream stability:** `anomalyco/rune` (or `zed-industries/gpui`) ships versioned **1.0** (or stable API-frozen 0.x) releases on crates.io with proven Windows DX12/DX11 + IME + AccessKit stability across Intel/AMD/NVIDIA laptops.
2. **Code editor parity (or product pivot):** Either a mature **MIT/Apache-2.0** Rust code editor crate matches Sage's CodeMirror 6 requirements (or the owner explicitly decides to spin off / sunset Sage's Editor Mode in favor of an Agent-only shell).
3. **Browser boundary clarity:** Either `wry`/WebView2 compositing cleanly solves native airspace/Z-order in GPU windows, or the owner approves a lazy CEF sidecar (~135 MB download).
4. **Clear user-facing ceiling hit on Tauri 2:** Measured WebKit/WebView2 divergence or WebView2 idle memory becomes an actual adoption blocker that Tauri 2 cannot mitigate — *after* Sage's UX and multi-harness reliability have already won users.

Because Sage's **25-crate zero-Tauri layering wall** is strictly enforced by CI, waiting costs **zero architectural lock-in** and lets Anomaly and Zed absorb the brutal pre-1.0 Windows DX12, IME, AccessKit, and editor-crate R&D costs on their own balance sheets. *(Pass 2 disputes "zero lock-in": the wall protects the backend, not the ~160k-LOC UI that grows every month. See Section 10.5.)*

### 9.3 Open Owner Decisions

1. **Product Scope Confirmation:** Is full Editor Mode (CodeMirror 6, Explorer, Search & Replace, Git, Outline) a permanent pillar of Sage, or could you envision an Agent-only product direction? *(If Editor Mode stays permanent, Rune is disqualified today; if Agent-only were ever chosen, Rune becomes far more viable in 12 months.)*
2. **Immediate Investment Approval:** Should we prioritize **Option A+** — specifically (a) Rust-to-TS IPC codegen, (b) headless real-backend `agent-snap` visual verification, (c) extending the existing weekly `harness-protocol.yml` drift CI to daily cadence and ACP harnesses, and (d) extracting the remaining pure-Rust modules from `src-tauri/src/`?
3. **Timeboxed Spike Option:** If you want empirical hands-on proof before closing the question for 12 months, would you like a strict **1-week throwaway spike** embedding `sage-acp-service` directly in a minimal Rune or GPUI window on Windows to measure real compile times, idle RAM, DX12 resize feel, and VRAM on your hardware?

---

## 10. Independent Second Opinion & Critique (Claude Opus 5.5 High)

> [!IMPORTANT]
> **Pass 2 verdict: modify.** I agree with Pass 1's headline (do not rewrite the UI today), partly for different reasons. Rune is ruled out today by Sage's supply-chain policy before the editor gap even comes into play. I reject two of Pass 1's load-bearing claims: that **waiting is free**, and that the crate wall already makes a native shell **"a one-layer swap"**. Neither holds at this repository's velocity. The hedge that actually works is to move UI *state* into Rust now, decide the browser engine separately from the UI toolkit, and run a GPUI-only velocity spike within a quarter rather than in 12–18 months.

### 10.1 Method and What Was Independently Verified

- **Repository:** re-ran `node scripts/line-count-ratchet.mjs` at HEAD `b9e6a7ba8` (2026-12-10). Produced per-directory splits with a scratch script that imports the ratchet's own exported classifier and `scripts/lib/rust-source.mjs`. Counted `#[tauri::command]` attributes, `cfg(windows)` gates, `deny.toml` bans and sources, CI workflows, `scripts/dev-live.mjs`, and the provenance of `docs/performance/measured-budgets.json`. Ran a `git log` path heuristic over fix commits.
- **Upstream:** web searches against the `anomalyco/rune`, `anomalyco/opencode-rune`, `zed-industries/gpui`, and `longbridge/gpui-component` repositories, issues, and docs, plus Ghostty and Tauri documentation. No clones or builds, so upstream facts carry **medium** confidence.

**Confirmed as Pass 1 stated:** 25 Tauri-free crates, enforced by `scripts/cargo-layering-policy.mjs` *and* `deny.toml` `[bans]` wrappers; 290 `#[tauri::command]` endpoints; the L0, L2, L3, L4, L5, and fixture layer LOC totals (exact); the per-area frontend LOC in Section 4.3 (exact; only the headline totals were stale); `sage.exe` = 39.89 MiB; the 595,001-line / 52.5 MB / 139.7 ms editor mount; the `CdpTransport` seam (`crates/sage-browser/src/devtools/transport.rs:28`) and zero `tauri`/`wry`/`webview2-com` dependencies in `sage-browser`; `docs/architecture.md:72`; Claude-ACP and Antigravity sharing `StandardAcpRuntime`; `upgrade.mjs --classify`. Upstream: Rune and `opencode-rune` are MIT; Rune is not on crates.io and is consumed by `dev`-branch git rev; `rune-headless` exposes `--snap`/`--tree`/`--script`; the lazy CEF download is ~127–142 MB; `rune-luau` supports `--plugin-hot`; `libghostty-vt` needs Zig; GPUI is Apache-2.0, standalone on crates.io (0.3.x), and uses DX11 + DirectWrite on Windows; Zed's `editor` crate is GPL; `gpui-component` is Apache-2.0 with a rope editor rated for ~200k-line files, Tree-sitter, LSP hooks, and an experimental `wry` webview feature.

### 10.2 Factual Corrections Applied to Sections 1–9

| # | Pass 1 claim | Verified fact | Why it matters |
|---:|---|---|---|
| 1 | 427,526 / 475,300 LOC; `crates/` = 210,000 prod | **439,864 / 482,779** at HEAD; `crates/` = **216,677**. The baseline JSON is a ratchet ceiling snapshot from 2026-12-08, already +12,338 prod lines behind HEAD | Low for the verdict; high as a signal of growth rate (10.5) |
| 2 | `sage-acp-*` + `sage-binding-*` = "~222k non-test Rust lines" | **~157k prod** (~322k incl. tests); 222k exceeds all of `crates/` prod | Overstated how much of the code is backend |
| 3 | Browser host "19,311 lines"; OpenCode avoided a "50k-line" browser subsystem | `src-tauri/src/browser/` = **12,253 prod** + 7,058 test; with `sage-browser`, ~26.8k prod | The browser port is smaller than stated |
| 4 | Portable `src-tauri` Rust ~7.5–9k; "0 Tauri hits outside terminal IPC"; `project_registry/` and `settings_store/` are portable directories | **~6.0k prod**; `editor_runtime/` also contains Tauri glue; those two directories hold only tests (their prod code is in root `.rs` files) | Phase 0 is smaller |
| 5 | `sage-dev-bridge` ~1,575 prod | **739 prod** + 836 test | Minor |
| 6 | "Measured **desktop** budgets" (34.4 / 17.5 / 0.033 ms) | Recorded by `tests/ui/*.spec.ts` in **headless Playwright Chromium against the `ui-fixture` harness** (`/tests/ui/fixtures/chat-performance.html`) | **High.** Option A's "already measurably fast" rests on simulator numbers, which `AGENTS.md` says never count as a live check |
| 7 | "97.8 KiB gzip initial JS" | **95,022 B measured** against a **97,800 B cap** | Minor (cap vs. measurement, and KiB vs. kB) |
| 8 | Editor has "Go to Definition" | **No LSP and no Go to Definition** in `src/`; it has Go to Line | Lowers the editor bar, which favors GPUI |
| 9 | "Wire `upgrade.mjs` into scheduled CI" proposed as new | **Already exists:** `.github/workflows/harness-protocol.yml`, weekly, with issue reporting; `codegen.mjs` already emits exhaustive Rust wire enums | Option A+ item 3 is mostly done, so its leverage is already priced in |
| 10 | `src-tauri/src/acp/tests/render_parity.rs` | `crates/sage-acp-service/src/tests/render_parity.rs` | Path |
| 11 | OpenCode's original desktop app was Electron | **Tauri → Electron → Rune.** The reported reasons for leaving Tauri were WebKit performance and inconsistency on macOS/Linux, plus fragile sidecar spawning | **High.** A direct peer left Tauri over the exact weakness Option A carries |
| 12 | Agent-snap boots "`sage` with `--dev-bridge`" | No such flag. `npm run dev` runs `tauri dev --features browser-bridge` against a throwaway profile and **refuses to run on macOS** | Agent-snap is Windows-only today |
| 13 | Zig is needed "to produce `ghostty-vt-static.lib`" for MSVC | The static library **does not link with MSVC `link.exe`**; MSVC builds must ship `ghostty-vt.dll` or switch to a clang/GNU target | Packaging friction is worse than stated |
| 14 | Rune maturity: git rev pins | Rune also requires `[patch.crates-io]` **forks** of `winit`, `wgpu-hal`, `parley`, and `accesskit_*`. Sage's `deny.toml` has `unknown-git = "deny"` and `allow-git = []` | **High.** Rune cannot be adopted without a supply-chain policy change |
| 15 | Bug-bucket shares (60/20/12/8%) "proven" | Unmeasured. A path heuristic finds UI fixes ≥ backend fixes (Section 5.1) | **High.** Changes the problem diagnosis |
| 16 | Deep browser features shown as cross-platform; Linux discussed as a shipping target | Deep browser features are **Windows-only** (104 `cfg(windows)` gates in `src-tauri/src/browser/`); Sage packages only Windows + macOS | Reframes both the CEF and macOS arguments |
| 17 | GPUI AccessKit "progressing"; `gpui-webview`/`lb-wry` | An AccessKit bridge is now present, though component coverage is incomplete; the webview is `gpui-component`'s experimental `wry` feature | Precision |

**Unverified, so softened or flagged rather than asserted:** the Rune PR number `#1222`, the NVIDIA command-list and `EnumAdapterByLuid` items, `rune-mermaid` coverage, Zed's `DXGI_GPU_PREFERENCE_MINIMUM_POWER` (removed), GitHub star counts, and **every RAM, startup, and installer figure in Section 6**, on both sides.

### 10.3 Where Pass 2 Agrees with Pass 1

- **No full rewrite now.** Rune in particular is not a candidate today: it is git-only, forks foundational crates, and is blocked by `deny.toml`, quite apart from the editor gap.
- The backend wall is real and valuable: about 51% of prod LOC carries over unchanged.
- Upstream harness wire drift is orthogonal to the UI toolkit. No renderer fixes Codex renaming a field.
- Rune's headless-first runtime is the most valuable idea in this whole space and should be copied in spirit.
- Extracting the ~6k LOC of portable Rust from `src-tauri/src/` pays off under every option.
- The code editor and the browser engine are the two hard pieces of any migration.

### 10.4 Pessimistic Biases Against Rune / GPUI (Where Pass 1 Is Too Harsh)

1. **The effort model ignores how this repository is actually built.** The whole 440k-prod-LOC codebase dates from 2026-07-31, about 4.3 months ago. In the 30 days since 2026-11-10 there were **667 non-merge commits**, and `src/` production TS/TSX/CSS moved **+113.7k / −60.9k raw lines (net +52.8k)**. A "10–18 months with 1–2 senior engineers" estimate is calibrated to human typing speed, not to a team that churns more than a third of its frontend per month. For agent-driven work the bottleneck is verification and parity specification, not authoring. The counterweight is real too: agent velocity against a pre-1.0 Rust UI API with 10–40 s compile loops may be far lower than against React with Vite HMR. That should be **measured in a spike, not assumed in either direction**.
2. **The 205k LOC of UI tests are counted only as rewrite cost.** In an agent-driven port they are the executable specification. Their value carries over even where their code does not.
3. **Headless-first changes long-term agent economics, not just testing.** If most future UI work is agent-authored, an architecture where every iteration can verify itself deterministically in-process (PNG + AX tree + virtual clock, no browser, no dev server, no focus) compounds over time. Pass 1 treats `rune-headless` as a nicer test harness; for an agent-built product it may be the main productivity lever. Agent-snap recovers screenshots, but not determinism (no virtual clock, so animations and streaming will flake) and not native-host coverage.
4. **Cross-OS divergence is underweighted.** Sage is already, in practice, a Windows application with a degraded macOS port. The deep browser features are compiled out on macOS (clearing data reports "requires Windows WebView2"), `npm run dev` refuses to start on macOS, and the closest peer left Tauri over WebKit. Developer tools skew toward macOS users. If macOS matters, this is the dominant structural risk of Option A, and **nothing in A+ addresses it**.
5. **CEF is framed purely as cost, and the browser decision is bundled with the toolkit decision.** On macOS a CEF engine would *add* the CDP agent control, annotation, and device emulation Sage lacks today. A lazily downloaded CEF sidecar behind the existing `CdpTransport` seam could host the in-app browser **under Tauri as well**. Tauri's own CEF runtime is also in alpha. Bundling the two decisions makes both look worse than they are.
6. **GPUI and Rune are lumped together.** GPUI is on crates.io, Apache-2.0, uses conservative DX11, has years of production use in Zed, and has an Apache-licensed editor component with LSP hooks Sage itself lacks. Given that Sage has no LSP, the 10–14-week GPUI estimate for Phase 3 is credible. GPUI is the only realistic native candidate; Rune is the pattern library.
7. **Option A's own upstream churn is rated "Low".** WebView2 is an Evergreen runtime that changes behavior on users' machines without a Sage release. It also brings a multi-process `msedgewebview2.exe` tree and child-webview airspace and positioning quirks. These are real recurring costs, just familiar ones.

### 10.5 Optimistic Biases in Option A+ (Where Pass 1 Is Too Generous)

1. **"Waiting costs zero architectural lock-in" is false.** The crate wall protects the backend, not the UI. At roughly +50k net raw frontend lines per month, a 12–18-month wait could plausibly add another frontend the size of today's (extrapolated from the last 30 days), and every line of it would be rewritten in any future migration. The escape hatch is also not "a one-layer swap" today: the ~136k LOC of TS includes real state machines (`src/domain/acp/acpProjection.ts`, Zustand stores, composer and steering logic) that a native shell would have to reimplement. Lock-in is building at a measurable rate.
2. **Agent-snap over Playwright Chromium is not WebView2 or WKWebView testing.** It catches CSS layout, overflow, clipping, and contrast in Blink, which is good coverage because WebView2 shares Blink. It misses WebView2 host integration (child-webview placement and airspace, per-monitor DPI transitions, focus and IME, the `ipc:`/custom-protocol path, CSP, window chrome) and misses WebKit entirely. It is also mostly what `npm run dev` plus a browser already gives you; the new part is a scripted scenario runner. Pass 1 missed two cheap upgrades: **(a)** add a Playwright **WebKit** project as an imperfect but useful WKWebView proxy, and **(b)** on Windows debug builds, attach Playwright `connectOverCDP` to the **real** WebView2 through its remote-debugging port (for example via `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`), which tests the actual host.
3. **Rust-to-TS codegen moves complexity rather than removing it.** Generated types remove field-shape drift, which is one slice of Bucket 3. But today's TS decoders validate IPC input at runtime, so replacing them with bare types removes a safety net unless validators are generated too. `ts-rs` is a new dependency that `AGENTS.md` requires documenting. Projection drift (stale caches, coalescing races, ordering) is not a type problem. And 290 commands stay 290 commands. Codegen is worth doing; "kills Bucket 3 completely in 2 weeks" was never accurate.
4. **The drift CI Pass 1 proposes already runs**, and harness pain persists anyway. That is evidence the remaining harness cost lies in **response time and translator complexity** (Section 5.2 item 2), not detection.
5. **The performance case rests on fixture numbers.** The repository contains no live WebView2 RSS, startup, or input-latency measurement. Option A's "already fast" and Options B/C's "2×–4× RAM win" are both unproven for the real app.
6. **The re-evaluation triggers cannot be falsified.** "ALL four", plus "after Sage has already won users", plus a 12–18-month horizon, amounts to a polite "never". An ADR's triggers should be measurable, each sufficient on its own, and dated.
7. **A+ does nothing about the largest fix locus.** UI-path fixes (157) outnumber harness-path fixes (128), yet A+ has no item that lowers the UI-layer defect rate (smaller CSS surface, fewer bespoke primitives, deterministic visual regression), because Pass 1 put UI glitches at about 8%.

### 10.6 Independent Recommendation: "A+ with a Real Escape Hatch"

**Agree** that there should be no rewrite now. **Dissent** on the strategy of waiting passively.

**Next 4–8 weeks**

1. **Move UI state into Rust view-models; this is the actual hedge.** Move presentation and projection state (ACP transcript projection, chat, composer and steering state machines, the workbench tab model) out of TypeScript into a Tauri-free crate that emits bounded, render-ready snapshots and deltas. TypeScript becomes a thin renderer. This:
   - removes Bucket 3 at the root, because there is no TS reducer left to drift;
   - matches the `AGENTS.md` invariant that "Rust and SQLite own durable truth; the WebView owns disposable rendering state only";
   - turns any future GPUI shell into a genuine renderer swap;
   - gives agents deterministic, `cargo test`-level verification of UI *state* today, which captures Rune's headless benefit for logic with no GPU stack.
   Codegen then targets one small, stable snapshot schema instead of 290 commands. It must stay within the existing guardrails: bounded lists, no generic IPC.
2. **Verification upgrades, scoped honestly:** agent-snap, plus a Playwright WebKit project, plus real-WebView2 `connectOverCDP` on Windows. Record **live** RSS, startup, and input-latency baselines with `sage-resource-monitor` alongside the fixture numbers.
3. **Decide the browser engine separately:** settle whether macOS in-app browser parity matters. If it does, prototype a lazily downloaded CEF engine for the in-app browser behind `CdpTransport` **under Tauri**, and track Tauri's CEF runtime.
4. **Keep Pass 1's sound items:** portable-module extraction; daily drift CI plus ACP-harness contracts; idle WebView2 discipline.

**Within ~3 months**

5. **A 2-week GPUI-only spike.** Not Rune, which is blocked by `deny.toml` and its forks; revisit Rune only if it publishes to crates.io without forks. Scope it to one real surface: the Agent chat transcript and composer, driven by the Rust view-model from step 1, with `sage-acp-service` in-process, on Windows (and macOS if hardware allows). Measure:
   - **(a)** agent authoring velocity: iterations and wall-clock time to build three representative tool cards, compared with React;
   - **(b)** the edit → compile → see loop;
   - **(c)** live idle RSS and VRAM against the measured Tauri baseline;
   - **(d)** CJK IME, a Narrator/VoiceOver smoke test, and DX11 live resize;
   - **(e)** binary size delta.
   Write the kill criteria down before the spike starts.

**Triggers to open a migration decision** (any one is sufficient; each is measurable):

- The spike shows agent velocity within about 1.5× of React with an acceptable compile loop, **and** the view-model layer is in place.
- macOS usage or macOS-specific defects cross an owner-set threshold that WKWebView or Tauri cannot close.
- Live-measured idle memory becomes a top user complaint.

**Gates that must all pass before an actual migration:** a crates.io-published, MIT- or Apache-licensed toolkit that passes `deny.toml` unchanged; AccessKit coverage for lists, text inputs, and the editor; a written plan for Editor-mode parity.

**Explicitly avoid:** taking Rune via git dependencies, and any "incremental" hybrid that embeds the existing React WebView inside a GPUI window. That means two UI stacks plus airspace problems, the worst of both options.

### 10.7 Sharp Questions for the Owner

1. **How much does macOS matter?** Sage already ships a DMG with no deep browser and no dev loop. If macOS users matter, the current architecture has a structural gap that A+ does not touch.
2. **May the in-app browser engine be a lazily downloaded CEF rather than a bundled one?** That single policy call opens macOS browser parity under *any* UI toolkit.
3. **Will you accept moving UI state logic into Rust view-model crates,** at some cost to TS-only iteration speed? That is the price of an escape hatch that actually works.
4. **Is the UI surface itself the problem rather than the toolkit?** The frontend grew by about 50k net raw lines in 30 days, and UI paths take the most fixes. Would a shrinking frontend ratchet do more than any framework change?
5. **What is the decision metric?** If it is agent velocity per shipped feature, fund the GPUI spike explicitly as a velocity experiment rather than a renderer demo.
6. **Is LSP / Go to Definition on the roadmap?** If so, `gpui-component` already has hooks, while CM6 would need an LSP client integration, and the editor comparison shifts toward GPUI.

### 10.8 Confidence and Limits

- **Repository facts:** high. Re-measured at `b9e6a7ba8` with the repository's own counting rules.
- **Upstream facts:** medium. Based on search-engine summaries of repositories, issues, and docs; nothing cloned or built. Star counts and specific issue numbers are unverified.
- **Fix-commit heuristic:** low to medium. A subject regex plus path globs is not a defect taxonomy. The direction (UI ≥ backend) holds up; the exact shares do not.
- **Section 6 resource figures:** unverified by either pass. Measure them before relying on them.

---

## 11. Locked Owner Decisions, Live Akaza Baseline & Execution Plan (2026-12-10)

Following owner review of Sections 1–10 and live 5-conversation multi-harness dogfooding of `sage.exe` (`b9e6a7ba8`) on Akaza, the strategic ambiguities from Sections 9.3 and 10.7 are resolved below.

### 11.1 Locked Owner Product & Architecture Decisions

| # | Decision | Status | Architectural Consequence |
|---:|---|---|---|
| **D1** | **Windows + macOS + Linux end-to-end parity is P0.** | **LOCKED** | Elevates Tauri 2's WebView2 / WKWebView / WebKitGTK divergence from a secondary concern to a structural liability. Raises the strategic value of a single pixel-identical GPU renderer (`zed-industries/gpui`: DX11 / Metal / Vulkan). |
| **D2** | **Editor Mode + future LSP / Go to Definition is permanent.** | **LOCKED** | Disqualifies Agent-only UI frameworks without a credible code-editor path. Favors `longbridge/gpui-component` (Apache-2.0, rope editor + Tree-sitter + LSP hooks) over Rune (`rune-edit` / `opencode-code-view`). |
| **D3** | **Anomaly Rune (`anomalyco/rune`) is definitively ruled out.** | **LOCKED** | Permanently excluded from spike and migration scope due to `deny.toml` git-fork policy violation (`[patch.crates-io]` forks of `winit`/`wgpu-hal`/`parley`/`accesskit_*`), pre-release `dev`-branch churn, and lack of a CodeMirror-class editor crate. Rune's *ideas* (headless visual verification, lazy out-of-process browser engine) remain pattern inspiration only. |
| **D4** | **Pinned Signed-In Web Apps as Zero-Setup Background Connectors / APIs is a core product pillar.** | **LOCKED** | Users sign into web apps once (Linear, Notion, Jira, GitHub, internal docs, localhost dev apps) and any chat / MCP / CLI flow can read or interact with them silently in the background without setting up separate MCP servers. Decouples the browser-engine decision from the UI toolkit (see §11.3). |
| **D5** | **Backend-first sequencing (all work on Akaza).** | **LOCKED** | Do **not** start a GPUI UI rewrite on top of fragile harness policies or TS-owned state machines. First harden the Rust harness stack (first-class native integrations for Pi, Claude Code, Codex, Antigravity + Standard ACP) and extract UI presentation state into Tauri-free Rust view-models (`crates/sage-ui-model`, specified in `docs/specs/harness-resilience-and-viewmodel.md`). Only after Phase 1 lands and passes live Akaza dogfooding, execute the timeboxed 2-week GPUI proof spike. |

### 11.2 Live Akaza `sage.exe` Empirical Baseline (`b9e6a7ba8`)

Live 5-conversation, 4-harness dogfooding on Akaza gave an owner-reported answer to the unmeasured performance gap noted in Sections 6 and 10.5, and an owner-reported defect list whose classification is pending reproduction (§11.5):

| Measurement (`sage.exe` @ `b9e6a7ba8`, Windows, 5 live chats, 4 harnesses) | Owner-Reported Value *(raw capture pending WS-6)* | Significance |
|---|---:|---|
| **Rust host (`sage.exe`) Private bytes** | **`25.1 MB`** | Confirms the 25-crate Rust backend + SQLite + 4 harness sessions is exceptionally lean. |
| **WebView2 process tree (`msedgewebview2.exe`) Private bytes** | **`346.3 MB`** *(incl. `186.0 MB` GPU process)* | **93.2%** of Sage's total **`371.4 MB`** desktop RAM footprint is the WebView2 UI host, not Rust. |
| **Cold start (`FirstPaint` / `FirstInteractive`)** | **`3,543 ms`** | ~5×–10× slower than Pass 1's unmeasured estimate (~350–700 ms); WebView2 bootstrap + JS parse/mount dominates startup. |
| **Transport / protocol framing errors, panics, EPIPE, crashes** | **`0`** | Indicates the core Rust transport & store engine is stable; the reported failures sit in policy guardrails, lifecycle accounting, and TS/React state (per-defect root causes pending reproduction, §11.5). |
| **Empirical defect split (12 owner-reported dogfood bugs; classification pending raw capture per §11.5)** | Reported across policy, lifecycle, and React/CSS layers | Suggests: (a) switching UI toolkits fixes 0 Rust policy/lifecycle bugs; (b) moving UI presentation state into Layer-4 `crates/sage-ui-model` directly eliminates TS projection drift. Raw capture to be committed under `docs/performance/` in WS-6. |

### 11.3 Cross-OS In-App Browser Engine Decision Matrix (Win + macOS + Linux)

Because D1 requires Windows + macOS + Linux end-to-end parity and D4 requires signed-in Pinned Web Apps acting as silent background APIs for every chat, the browser engine must be evaluated independently of whether Sage stays on Tauri 2 or adopts GPUI.

**Key platform fact:** Neither Apple `WKWebView` (macOS) nor `WebKitGTK` (Linux) exposes a public CDP-equivalent automation protocol (Playwright ships its own patched WebKit fork with a private protocol, not stock OS WebKit). Today's `src-tauri/src/browser/` relies on Chromium CDP via Windows WebView2 behind **104 `cfg(windows)` gates**, leaving macOS and Linux degraded.

| Dimension | Option B1: Lazy Opt-In Out-of-Process CEF Sidecar *(OpenCode Pattern)* | Option B2: Portable OS WebViews (`wry`: WebView2 / WKWebView / WebKitGTK) + Isolated-World JS Bridge |
|---|---|---|
| **Cross-OS parity (Win / macOS / Linux)** | **Identical single Chromium engine** on all 3 OSes. Zero WebKit/WebKitGTK divergence; kills 104 `cfg(windows)` browser gates. | **3 divergent engines** (Blink + WebKit macOS + WebKitGTK Linux); 3 cookie/profile/snapshot APIs; high Linux Wayland embedding risk inside Vulkan GPUI windows. |
| **Pinned Web Apps as silent background APIs (D4)** | **First-class:** Real CDP (`Page`, `DOM`, `Accessibility`, `Network`, `Input`) + **true offscreen rendering (OSR)** so pinned signed-in apps run silently in the background without stealing OS focus or fighting window Z-order. | **Partial:** One unified isolated-world JS runtime (`WKContentWorld` / `WebKitUserContentManager` / WebView2 `AddScriptToExecuteOnDocumentCreated`) covers ~85–90% of SaaS DOM snapshot/click/fill, **but** breaks on cross-origin iframes (requires frame-stitching), strict `isTrusted`/anti-bot/canvas apps, and network/device DevTools. |
| **Reuse of existing `crates/sage-browser` (~14.5k prod LOC)** | **~100% reuse** of `CdpPort`, snapshots, element handles, device emulation, diagnostics, password vault, and downloads across all 3 OSes behind `CdpTransport`. | Requires maintaining a second non-CDP automation backend alongside `CdpTransport`, or connecting to user-installed system Chrome/Edge for Tier-2 CDP tasks. |
| **GPUI window compositing ("airspace")** | **Hypothesis to test in Spike B:** CEF OSR can paint into a shared GPU texture (DXGI / IOSurface / dmabuf) so GPUI overlays float cleanly, **but** carries known OSR tradeoffs in native accessibility trees, IME, drag-and-drop, input latency, Linux accelerated OSR stability, and porting the 12,253-prod-LOC WebView2 host (§4.1). | **Hard:** Native OS WebViews always paint above GPU layers; requires strict non-overlapping pane layouts or modal cover-snapshots. |
| **Installer size & startup RAM** | **`0 MB` in Sage installer; `0 MB` RAM at startup** when unused. Downloads ~130 MB once on demand with SHA-256 verification — **identical to the on-demand download model Sage already ships in `crates/sage-voice` (ONNX Runtime + Parakeet)**. | **`0 MB` download**; reuses OS WebView binaries. |
| **5-year maintenance burden** | **Low-Medium (hypothesis for Spike B, §11.5 #4):** Maintain one CEF C-API sidecar wrapper + periodic CEF security bumps (out-of-process isolation keeps crashes/memory separate from Sage). | **High:** Ongoing 3-OS WebView quirk matrix + Wayland GTK/Vulkan airspace maintenance + degraded macOS/Linux capabilities. |

> [!TIP]
> **Browser Engine Decision Status (Open for Owner Confirmation Before Phase 2 Spike):**
> Earlier, the owner rejected *bundling* Chromium in the installer, then asked to evaluate OpenCode's lazy sidecar pattern. Under D1 (P0 Win/macOS/Linux) + D4 (Pinned Signed-In Web Apps as background APIs), **Option B1 (opt-in, lazily downloaded out-of-process CEF sidecar — `0 MB` installer, `0 MB` startup RAM, identical to `crates/sage-voice`'s on-demand model)** is the leading candidate for the lowest-maintenance 5-year architecture (a Spike B hypothesis, not a finding; see §11.5 #4). Option B2 remains viable only if the owner explicitly accepts reduced automation capability on macOS/Linux (or pairs OS WebViews with system-Chrome CDP attachment) to avoid any Chromium binary download. Final sign-off is needed before Phase 2 Spike B starts, **not** before Phase 1 backend work.

### 11.4 Sequenced Execution Roadmap (Backend-First on Akaza)

1. **Phase 1 — Backend Harness Resilience & Rust View-Model Layer *(Immediate — see `docs/specs/harness-resilience-and-viewmodel.md`)*:**
   - Unify first-class native harness admission, capability negotiation, and wire-tolerant decoding across **Claude Code (native `stream-json` SDK)**, **Codex (native `app-server` JSON-RPC)**, **Antigravity (`agy acp`)**, **Pi (native `--mode rpc`)**, and **OpenCode / Custom ACP**.
   - Remove brittle self-inflicted guardrails (exact-build Codex allowlist lockout, false-positive permission command hiding, whole-URL diagnostic over-redaction plus path-embedded secret leaks, noisy idle-park `WARN` with a reproduction-gated `ProtocolFailure` fix, unbalanced-delimiter fallback titles, and Pi access-mode reversion pending reproduction of draft loss vs. silent Rust fallback).
   - Introduce **`crates/sage-ui-model`** (**Layer 4**, Tauri-free, zero dependency on `sage-acp-service`) owning deterministic, `cargo test`-verified presentation state machines (reconciled `TurnBlock` projection over `AcpChatPage` + `ProjectionDeltaV1`, Composer/Access, Workbench Tabs, 2-Chat Split, Editor Review Session), extract the ~6k prod LOC of portable Rust still inside `src-tauri/src/`, and pass both Akaza live dogfooding **and** the Windows/macOS/Linux CI matrix (`ci.yml` + `main.yml`).
2. **Phase 2 — Timeboxed 2-Week GPUI Proof Spike *(After Phase 1 passes live Akaza dogfooding)*:**
   - Add a standalone binary crate (`apps/sage-gpui`) in the **same Cargo workspace** borrowing all pure-Rust `crates/` directly in-process (zero copy-paste, leaving current Tauri `sage.exe` untouched).
   - Wire `gpui` (`0.3.x`, Apache-2.0) + `longbridge/gpui-component` (Apache-2.0) directly to `sage-acp-service` + `crates/sage-ui-model` to render: (a) live streaming Chat + Composer + Approval card, (b) one `gpui-component` code editor tab, and (c) Spike B proving the chosen cross-OS browser boundary (Option B1 lazy CEF OSR or Option B2 `wry` isolated-world bridge) on Windows + Linux/macOS.
   - **Pre-written Kill Criteria (all must be measured against a committed, like-for-like idle Tauri baseline from WS-6; the owner-reported `371.4 MB` / `3,543 ms` figures are a 5-chat active session):**
     - Incremental UI crate compile-link cycle ≤ 15 s on Akaza.
     - Agent authoring velocity within ≤ 1.5× of React across 3 representative chat/tool cards.
     - Idle RAM ≤ 120 MB and cold start ≤ 800 ms (no browser tab open), with bounded VRAM and zero idle GPU spin.
     - Working Windows DX11 live-resize, CJK/dead-key IME, and basic Windows Narrator / AccessKit tree exposure.
     - Clean cross-OS compilation (`cargo check`) for Windows, macOS, and Linux targets. *(Audit note, §11.5: failing **any** criterion kills the spike. The RAM and cold-start thresholds need a like-for-like **idle** Tauri baseline, because the 371.4 MB figure is a 5-chat, 4-harness **active** session.)*
3. **Phase 3 — Incremental Pure-Rust GPUI Workbench *(Conditional on Phase 2 green gate)*:**
   - Build Agent Mode → Editor Mode + LSP → Terminal (`alacritty_terminal`, pure Rust, no Zig) → In-App Browser pane on top of `crates/sage-ui-model` and `crates/*`, keeping the Tauri shell live until GPUI reaches parity, then retire `src/` and `src-tauri/`.

### 11.5 Audit Corrections to Section 11 (Claude Opus 5.5 High, 2026-12-10)

These were verified against `b9e6a7ba8` during the companion audit (`docs/specs/harness-resilience-and-viewmodel.md` §8, Rev 1 verdict **REVISE**; Rev 2 verdict **GTG** in its §9). D1–D5 and the backend-first sequencing stand. The corrections are to evidence and framing:

1. **The 12-bug defect split (§11.2) is not established.** The companion spec's "exact root causes" do not survive code checks for four defects:
   - Pi URL mangling: an empirical probe shows ordinary URLs survive every redaction mode. The only `[path]` reproduction is a real local file path.
   - The idle-park `ProtocolFailure`: stdout EOF maps to `Exited`, not `ProtocolFailure`.
   - Title truncation: it is word-granular.
   - Pi access reversion: a durable per-session store already exists, and a silent Rust `turn_among` fallback is an equally plausible cause.

   The Pi access defect is also counted here as a Rust lifecycle bug while its cited cause is TypeScript. Read the 0 / 3 / 3 / 6 split as "owner-reported, classification pending reproduction", and read "Proves (a)/(b)" as "suggests". None of this changes the backend-first decision.
2. **No committed evidence backs the live Akaza figures** (`25.1 MB`, `346.3 MB`, `371.4 MB`, `3,543 ms`). Commit the raw capture (per-PID Private bytes, startup marks) under `docs/performance/` before Phase 2 uses them as kill-criteria baselines.
3. **The kill-criteria baseline must be like-for-like.** "Idle RAM ≤ 120 MB, no browser tab" cannot be judged against a 5-chat, 4-harness active total. Measure an idle Tauri baseline in the same scenario. State that failing any single criterion kills the spike.
4. **§11.3 Option B1 is presented one-sidedly.** CEF off-screen rendering has known gaps in accessibility (no native screen-reader tree for OSR views), IME, drag-and-drop, and input latency. An *out-of-process* sidecar must also share GPU textures across processes (DXGI shared handles / IOSurface / dmabuf), and accelerated OSR support on Linux has historically lagged. "Clean" compositing and "Low-Medium" maintenance are hypotheses for Spike B, not findings. B1 also still requires porting the 12,253-prod-LOC WebView2 host (§4.1), which the matrix does not price in.
5. **The D1 (Win + macOS + Linux P0) gates must exist in Phase 1.** The companion spec's WS-1..WS-6 gates are Windows/Akaza-only. The existing CI matrix (`ci.yml` Rust on `ubuntu-latest`; `main.yml` on `windows-latest` + `macos-latest`) should be a required Phase 1 gate for touched crates. *(Resolved in companion Rev 2 WS-6.)*
6. **`crates/sage-ui-model` belongs at Layer 4, not Layer 5** (§11.4 Phase 1 bullet 3), with no edge to `sage-acp-service`. An L5 crate that depends on the service, while the service emits its view models, is a dependency cycle (companion §8.2 C25–C26). *(Resolved in companion Rev 2 §5.1 and §11.4 above.)*

