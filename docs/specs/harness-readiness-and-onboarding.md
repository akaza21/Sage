# Harness readiness, first-run setup, and UX fixes

High-level specification for fixing slow or error-prone harness switching, adding a first-run setup wizard, replacing the generic sidebar robot icon, reorganizing Settings, and polishing the project picker search.

## Why these bugs happened

Measurements from `ASUS-A15` and code inspection traced every reported symptom to a specific root cause.

1. **Cold startup probes run repeatedly and never pre-warm models.**
   `BackendRuntime::open_in` in `crates/sage-gpui-core/src/runtime/mod.rs` initializes `DisplayVersionCache::default()` instead of `DisplayVersionCache::open_persisted(...)`. Every launch re-runs `--version` across installed CLIs with a 2-worker cap, emitting a `HarnessesUpdated` event on every single probe. Each event clears `WorkbenchState.harness_models_cache` and fetches models only for the single active harness. Switching to another harness starts a cold probe on click.
2. **Binary presence is conflated with readiness to chat.**
   `HarnessCatalog` marks a harness `available` as soon as its binary and version pass. On `ASUS-A15`, `agy.exe` (`v1.5.30`) is present, so Sage marks Antigravity `available`. Running `agy models` fails in 676 ms with `Error: Please sign in to view available models`. Sage does not surface sign-in state before you send a prompt or switch harnesses, and `antigravity_probe` caches the failure for 10 seconds even when you click Refresh. Also `KNOWN_HARNESS_SPECS` lists `agy acp --login`, while `agy 1.5.30` uses `agy login`.
3. **Uninstalled harnesses show a sign-in prompt instead of an install/setup action.**
   `render_model_popover` in `crates/sage-gpui-chat/src/agent/composer/model_menu.rs` does not check `install_state` when `models` is empty. On `ASUS-A15`, `claude` is missing from `PATH` (only broken temp npm shims exist), so `claude-code` is `not_installed`. Clicking the dimmed Claude tab still shows `Run 'claude auth login'. Complete sign-in in the terminal.` instead of telling you Claude Code is not installed and offering its install command or binary picker.
4. **Refresh races against discovery and keeps stale negative caches.**
   Clicking Refresh in the composer model menu starts background discovery and immediately requests models in parallel without invalidating cached probe failures or waiting for discovery to finish.
5. **Sidebar rows render a robot fallback instead of the active harness mark.**
   `resolve_chat_brand` in `crates/sage-gpui-core/src/agent_shared/chat_brand.rs` returns `None` whenever a chat has no persisted session (`last_binding_id` is empty, which is true for every new chat). `harness_brand_icon(None, ...)` renders `harnesses/generic.svg`, which is the robot icon. Switching harness or model in the composer does not update the active row's brand icon.
6. **Settings opens on Appearance instead of Harnesses, and mixes Agent and Editor sections in one flat list.**
   Clicking **Manage harnesses...** calls `open_settings(cx)`, which always lands on **Appearance**. The flat 10-item rail places **Editor** above **Harnesses**, even when you open Settings from Agent mode.
7. **Workspace folder search renders a cramped double-bordered pill.**
   `render_project_popover` in `crates/sage-gpui-chat/src/agent/composer/project_menu.rs` wraps `Input::new(filter_input).xsmall()` with default component appearance and focus ring instead of a borderless larger search field.

---

## Product goals

1. Every ready harness is discovered, verified, and has its model catalog pre-warmed in the background so switching harnesses is instant and never throws a surprise error.
2. Fresh installs guide you through a short first-run setup wizard (modeled on T3 Code, Orca, and OpenCode) before opening your first chat.
3. Missing or unauthenticated harnesses always show the exact action to fix them (sign in, install, or locate binary) instead of misleading errors.
4. Active chat rows in the sidebar always show the selected harness logo immediately, never a generic robot icon.
5. Settings stays one unified view (preserving `AGENTS.md`), organized clearly into **General**, **Agent**, and **Editor** groups, with direct deep-linking to **Harnesses**.
6. The **Workspace folder** search bar has no grey rounded pill border, is larger and easier to read, and filters all configured projects by name or path.

---

## High-level design

### 1. Four-state harness readiness model

Replace the coarse `available` / `unavailable` / `not_installed` presentation in the UI with four clear states derived from real backend probes:

| State | Meaning | Primary UI action |
| --- | --- | --- |
| **Ready** | Binary verified, auth check passed (or models listed), ready to chat now | Select and chat immediately |
| **Needs sign-in** | Binary installed and verified, but CLI reports unauthenticated (for example `agy models` asks to sign in) | **Sign in in terminal** (opens embedded terminal or copies exact command such as `agy login`, `claude auth login`, `codex login`, `pi`) |
| **Needs setup** | Binary found on disk but failed admission (version too old, missing Node, broken shim, drift) | Show plain reason + **Fix / Locate binary** |
| **Not installed** | No binary found on PATH or known local install roots | Show exact **Install** command (copy or run in terminal) + **Locate binary** |

On Windows, the sign-in, install and update commands of programs that npm installs start with `cmd /c`. PowerShell, the default terminal, picks npm's `.ps1` launcher for a bare `claude`, and the default execution policy blocks it. `cmd` finds the `.cmd` launcher or the `.exe`. Sage never changes the policy.

### 2. Fast startup, background pre-warming, and deterministic Refresh

- **Persist version cache on disk:** Open `DisplayVersionCache::open_persisted(profile_dir.join("harness-versions.json"))` so warm launches skip redundant `--version` spawns when binary mtime and size are unchanged.
- **Increase probe parallelism:** Raise `MAX_CONCURRENT_VERSION_PROBES` from `2` to `4` so Claude, Codex, Antigravity, and Pi probe in one wave.
- **Coalesce startup updates:** Emit one presence update and one final completion update (or update per-harness cache entries in place without clearing unrelated harnesses' cached models). Never call `harness_models_cache.clear()` on intermediate probe ticks.
- **Pre-warm all installed harnesses in parallel:** As soon as discovery admits installed harnesses, spawn bounded background probes for models and auth status across **all** admitted harnesses (not only the active one), caching results per harness.
- **Smart default selection:** Prefer the user's persisted default if it is **Ready**. Otherwise pick the first **Ready** harness before falling back to a **Needs sign-in** harness, and never auto-select a **Not installed** harness when another harness is usable.
- **Real Refresh:** Clicking Refresh invalidates negative probe caches (including `antigravity_probe` and Codex discovery), runs discovery to completion, and then refreshes models and auth status for every installed harness with a clear spinning state and completion toast.
- **Fix Antigravity auth command:** Update `KNOWN_HARNESS_SPECS` to `agy login` to match `agy 1.5.30`.

### 3. First-run setup wizard (T3 Code / Orca / OpenCode pattern)

When Sage launches on a fresh profile (`onboarding_completed == false` in `settings.db`), open a clean centered Setup Wizard modal before the main chat workspace. Users can also re-open it anytime from **Settings -> Harnesses -> Run setup wizard**. Only **Skip**, **Settings…**, **Start using Sage** and `Escape` end it; a click beside it does nothing, and `Tab` stays inside it.

#### Step 1: Detect and enable harnesses
- Runs automatic discovery across `PATH`, the saved Windows `Path`, known local install roots (npm, pnpm, Yarn, bun, Volta, fnm, Scoop, Cargo, `%LOCALAPPDATA%\agy\bin`, `%USERPROFILE%\.local\bin`), and detects partial/broken installs when helpful.
- Displays a compact checklist of supported harnesses (**Claude Code**, **Codex**, **Antigravity**, **Pi**, plus **Add custom path / ACP agent**):
  - **Ready** harnesses show a green badge, detected version, and an **Enabled** toggle (on by default).
  - **Needs sign-in** harnesses show an amber badge and a **Sign in** button (runs the exact login command in a terminal or copies it) plus **Re-check**.
  - **Not installed** harnesses show a muted badge, one-click **Copy install command**, and **Locate binary...** (browse or paste a path, Sage runs `--version` to identify and verify it, then asks **Use this harness?** to enable it immediately).
- Lets the user pick their **Default harness** from detected harnesses (pre-selecting the first **Ready** one).

#### Step 2: Device and first workspace
- Shows the auto-detected local machine name (for example `Asus-A15`) with an inline rename box.
- Offers **Add project folder...** to register one or more workspaces right away, or **Skip (start without a project)** to preserve projectless-by-default new chats.
- Clicking **Start using Sage** marks `onboarding_completed = true`, saves the chosen default harness and overrides, and lands directly in Agent mode with models already warmed.

### 4. Composer popover and active sidebar icon sync

- **Composer model popover (`model_menu.rs`):**
  - Renders state-aware empty bodies: **Not installed** shows the install command + **Locate binary** + **Manage harnesses...**; **Needs sign-in** shows the exact sign-in command + **Sign in in terminal** + **Re-check**; **Loading** shows a quiet loading indicator.
  - Clicking **Manage harnesses...** opens Settings directly on the **Harnesses** page.
- **Sidebar chat row icon (`list.rs` and `rows.rs`):**
  - Remove the generic robot fallback (`harnesses/generic.svg`) from active and unsent chats.
  - For the active chat (and any chat without a persisted `last_binding_id` yet), display the currently selected harness's official brand mark immediately as soon as you switch harness or model in the composer (for example, choosing Antigravity / Gemini 4 Neon immediately renders the Antigravity mark on that chat row).
  - Persist the selected binding on draft/new chats when created or switched so the row stays consistent across navigation, and omit the trailing icon cleanly if an old orphaned chat truly has no harness rather than showing a robot head.

### 5. Settings navigation and Harnesses page clarity

- Keep a single unified `SettingsView` (honoring `AGENTS.md` Editor/Agent parity), but organize the left navigation rail into three labeled groups:
  - **General:** Appearance, Keyboard Shortcuts, Resources, Data
  - **Agent:** Harnesses, Chats, Browser, Passwords, Voice
  - **Editor:** Editor
- Add `open_settings_section(section, cx)` so **Manage harnesses...** (and future links) jump directly to **Harnesses**.
- On the **Harnesses** page:
  - Add a **Run setup wizard** button beside **Refresh discovery**.
  - Group harnesses by readiness (**Ready**, **Needs setup or sign-in**, **Not installed**).
  - Restrict the **Default Harness** quick-selector to usable harnesses (with dimmed status tooltips for unready ones).
  - Surface **Sign in**, **Copy install command**, and **Locate binary** directly on unready cards instead of hiding them inside a collapsed **Configure** drawer.

### 6. Workspace folder picker search polish

In `crates/sage-gpui-chat/src/agent/composer/project_menu.rs`:
- Remove the cramped grey rounded box and focus ring around `Search projects...`.
- Render a clean, full-width borderless search row (`34 px` tall, `13 px` text, leading search icon, subtle bottom hairline separator).
- Filter across **all** configured projects in `WorkbenchState.projects` by both project name and workspace path.

### 7. Voice model download and composer dictation

`crates/sage-voice` already implements the out-of-process Parakeet ONNX worker and download protocol, while `Settings -> Voice` currently only shows read-only status (`Not downloaded`) and clicking the composer Mic button opens Settings on Appearance.

- Add **Download model (~653 MB)** (with live progress bar, cancel, and **Remove local cache** once installed) directly on the `sage-voice Worker` card in **Settings -> Voice**.
- Wire the composer **Mic** button to start/stop dictation when the model is ready, or deep-link straight to **Settings -> Voice** with a clear prompt to download when not installed yet.

---

## Verification plan (after spec approval)

1. **Cold and warm startup benchmarks:** Measure time from launch to all installed harnesses ready and models cached on `ASUS-A15`.
2. **Stress test harness switching and Refresh:** Rapidly click across Claude, Codex, Antigravity, and Pi tabs during and after discovery, click Refresh repeatedly, and verify zero crashes, zero stale negative caches, and accurate state messages for every harness.
3. **First-run wizard live test:** Launch `sage-gpui.exe` against a brand-new `SAGE_PROFILE_DIR`, verify the wizard opens, detects Codex/Antigravity/Pi and missing Claude, tests **Locate binary**, **Sign in** action, default harness pick, and project add, and confirms the wizard does not reappear on relaunch.
4. **Visual and interaction verification:** Confirm in live screenshots that the sidebar robot icon is gone and updates live on harness switch, **Manage harnesses...** lands on **Harnesses**, Settings groups General/Agent/Editor cleanly, and **Workspace folder** search has no grey pill ring and filters all configured projects.
5. **Repo quality gates:** Run `npm run check:policy`, `node scripts/rust-module-cycles.mjs`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo deny check`, `cargo machete`, and `cargo test --workspace`.
