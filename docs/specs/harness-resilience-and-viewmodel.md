# Backend Harness Resilience & Pure-Rust View-Model Architecture Specification

> This is the plan as it was written. Paths and names in it, such as `apply_delta`, `effective_prompt` and `probe_usage`, may no longer exist in the code.

| Metadata | Value |
|---|---|
| **Status** | **Revision 2 — GTG** (Pass 2 verified by Claude Opus 5.5 (High), 2026-12-10; all 11 §8.4 items resolved; Pass 2 in-place corrections listed in §9.3). Execution of WS-0..WS-6 may start under §6 sequencing. |
| **Companion ADR** | [gpu-native-ui-evaluation.md](./gpu-native-ui-evaluation.md) (Section 11: Locked Owner Decisions & Backend-First Sequencing) |
| **Target Codebase** | Sage (`Cargo.toml` workspace at HEAD `b9e6a7ba8`, 25 Tauri-free library crates + `src-tauri` + React/TS frontend) |
| **Primary Author** | Gemini 4 Neon (High) |
| **Independent Reviewer & GTG Gate** | Claude Opus 5.5 (High) — see Section 8 (Rev 1 Audit) & Section 9 (Rev 2 GTG Gate) |
| **Target Harnesses (First-Class Native)** | **Claude Code** (`claude --output-format stream-json`), **Codex** (`codex app-server`), **Pi** (`pi --mode rpc`), **Antigravity** (`agy acp`), plus **OpenCode & Custom ACP** |
| **Platform Scope** | Windows, macOS, and Linux end-to-end parity (P0 — verified via Akaza live runs + Ubuntu/Windows/macOS CI matrix) |
| **Owner-Reported Akaza Baseline (`b9e6a7ba8`; raw capture to be committed in WS-6)** | `25.1 MB` Rust host (`sage.exe`) across 5 active chats & 4 harnesses (`0` crashes, `0` panics, `0` EPIPE, `0` `ERROR`s); `346.3 MB` WebView2 (`371.4 MB` active total); `3,543 ms` cold start |

---

## 1. Executive Summary & Architectural Philosophy

Sage's job is to be a **rock-solid, cross-platform UI renderer and durable workbench** for any coding harness the user chooses — with **first-class native integrations** for **Claude Code**, **Codex**, **Pi**, and **Antigravity (`agy`)**, alongside **OpenCode / Custom ACP**.

### What Live Akaza Dogfooding (`b9e6a7ba8`) & Code Audits Showed

Owner-reported live 5-conversation, 4-harness dogfooding on Akaza (`sage.exe @ b9e6a7ba8`; raw capture to be committed under `docs/performance/` in WS-6) ran all 4 harnesses simultaneously with a `25.1 MB` Rust host and zero crashes, zero panics, zero EPIPE errors, and zero `ERROR` logs. Cross-checking the 12 reported defects directly against HEAD `b9e6a7ba8` (including an empirical probe in §8.1) separates **code-verified defects** from **hypotheses requiring raw log/fixture capture before coding**:

| # | Akaza Symptom | Layer | Code Verification Status at `b9e6a7ba8` |
|---:|---|---|---|
| 1 | Codex `v0.175.0` locked to `Read-only` & stripped of optional capabilities | Rust policy (5 crates) | **Verified:** Exact-build allowlist in `codex_proven_builds.json` (`0.146.0`–`0.170.0`) gates **8 call sites across 5 crates** (`characterisation.rs:23`, `registry/access.rs:45`, `degrade.rs:81`, `turn_policy.rs:27`, `state/goal.rs:42`, `service/child_transcript.rs:136`, `registry/record/browser_mcp.rs:8`, `sage-acp-store/src/store/history_sessions.rs:115`). |
| 2 | Claude Code benign shell approval commands hidden | Rust redaction (`sage-acp-core`) | **Verified [probe]:** Two gates (`redaction/text.rs:136-147` first, `redaction/command.rs:33-37` second) return `ForbiddenContent` → `CommandSummaryError::Hidden` whenever any shell token is an absolute path, affecting **10 production callers across 3 binding crates** (including tool rows and Pi's `bridge/files.rs:101`). |
| 3 | Pi error text showing `See: [path] [path]` | Rust redaction (`sage-acp-core`) | **Hypothesis (unverified) pending raw Akaza capture [probe]:** Empirical probing proved 20 ordinary `http(s)://` URL shapes survive all 4 redaction modes untouched; only local file paths become `[path]`. Meanwhile, probing uncovered **two verified URL defects**: (a) sensitive query params blank the *entire* URL, and (b) path-embedded credentials (Slack webhooks, Telegram bot tokens) **leak today**. |
| 4 | Pi `Workspace edits` reverting to `Read-only` on failed start | Rust + TS access state | **Hypothesis (unverified) pending reproduction (2 competing causes):** (a) No chat-keyed pre-session row exists in `chat_access_choices` before session 1, and `chatAccessDrafts.ts:47-58` consumes the TS draft after `startSession`; (b) Rust's `turn_among` (`access_policy.rs:247-258`) silently falls back to `PI_READ_ONLY` whenever `bridge::install::installed(version)` errs or `!runs_tested_features()`. |
| 5 | Spurious `WARN` + `ProtocolFailure` on idle parking | Rust runtime (`sage-acp-runtime`) | **Log noise verified; state-machine cause is a hypothesis pending Akaza log capture:** `reader.rs:36,60` unconditionally logs `WARN` (verified). However, stdout EOF maps to `TreeExit::Exited { code: None }`, not `ProtocolFailure`; `ProtocolFailure` comes from `failed()` in `live_runner/drive.rs` (rejected late idle frame, unexpected mailbox message, or `ReaderTerminal::Io`). Must capture exact `live_runner.drive.*` checkpoint before changing park disposition. |
| 6 | Fallback chat title cuts awkwardly | Rust title (`sage-acp-core`) | **Verified [probe]:** `prompt_title` (`prompt.rs:76-106`) is **word-granular** (only an over-long first word is grapheme-cut). Real defects: unbalanced opening quotes/brackets at word boundaries (`Explain "why does the idle park`) and grapheme-cut over-long first identifiers. Balanced backticks already stay intact. |
| 7 | Duplicate `"Editing files"` rows above edit approval card | Frontend TS (`acpTurnState.ts:236-243`) | **Verified:** `editingFallback` only suppresses when an edit tool has `toolState === "inProgress"`, ignoring `pending` and `waitingForApproval`. One-line immediate fix in WS-0, then mirrored in `sage-ui-model`. |
| 8–12 | Composer clipping `Mark reviewed` / `Needs follow-up`, light bubble contrast, `EditorChatPopover` chip wrapping, Resources chart 1–2 samples, duplicate ARIA labels | Frontend React/CSS/A11y | **UI polish (ship immediately in WS-0):** Independent of backend/view-model work. |

### Four Non-Negotiable Architecture Principles Going Forward

1. **First-class native harness adapters, NEVER forced under ACP.**
   Each target harness keeps its own dedicated native Rust binding crate (`sage-binding-claude`, `sage-binding-codex`, `sage-binding-pi`, `sage-binding-acp`) speaking its vendor's official native SDK/CLI wire protocol, translating directly into **one canonical, tolerant Rust event & durable store model** (`sage-acp-protocol` → `sage-acp-store`).
2. **Keep real security & memory guardrails; delete friction & false-positive guardrails.**
   Keep process-tree containment (Win32 Job Objects / Unix process groups), bounded wire/list/transcript limits (`AGENTS.md`), post-hoc turn-access enforcement (`IngressError::TurnAccessRefused`), native confirmation tokens for permissive access modes, and **strict secret/credential redaction**. Delete exact-build runtime lockouts on newer Codex releases, fail-closed teardowns on ignored notifications, and over-aggressive path rules that hide benign workspace commands.
3. **One Rust owner for UI presentation state (`crates/sage-ui-model` at Layer 4).**
   Move deterministic presentation projection (`AcpChatPage` + `ProjectionDeltaV1` → bounded, per-turn memoized view models) out of TypeScript reducers into a Layer-4 Tauri-free Rust crate (`crates/sage-ui-model`) that `sage-acp-service` or the shell invokes — zero dependency cycles, `BoundedVec` everywhere, deterministic `cargo test` coverage.
4. **Build the exact boundary GPUI needs while shipping immediate fixes on Tauri today.**
   Ship quick-win user-visible UI/log fixes immediately (`WS-0`) rather than holding them hostage to a refactor, harden the Rust harness stack (`WS-1`, `WS-2-lite`, `WS-3`), build the clean Layer-4 view-model boundary (`WS-4`, `WS-5`), and verify across **Windows, macOS, and Linux CI plus live Akaza dogfooding** (`WS-6`) before launching Phase 2's timeboxed GPUI spike.

---

## 2. Current 7-Layer Pipeline Audit vs. Target 4-Layer Architecture

### 2.1 Why the Current Pipeline Feels Like "6–7 Layers of Guardrails"

Today, a single event from a harness passes through **seven distinct translation/gating layers**, several of which duplicate checks asymmetrically across harnesses or maintain divergent state:

```mermaid
flowchart TD
    subgraph Today["Today (7 Layers — Split-Brain & Asymmetric Guardrails)"]
        H1["1. Native CLI Process<br/>(claude / codex / pi / agy)"] --> F1["2. Process Containment + Framer +<br/>Structural JSON Scanner"]
        F1 --> G1["3. Asymmetric Admission & Exact-Build Gates<br/>(codex_proven_builds.json in 8 sites across 5 crates!)"]
        G1 --> B1["4. Native Binding Crate<br/>(strict fail-closed Malformed on ignored notifications)"]
        B1 --> R1["5. Over-Strict Permission Path Gates & Noisy Shutdown<br/>(text.rs + command.rs hide abs-path cmds; reader.rs WARNs)"]
        R1 --> S1["6. SQLite Store + 290 Tauri Commands<br/>(src-tauri/src/commands/)"]
        S1 --> TS1["7. TypeScript Reducers & Zustand Stores<br/>(acpTurnState, toolActivityRollup, chatAccessDrafts, tabState)"]
    end

    subgraph Target["Target (4 Clean Pure-Rust Layers + Thin Renderer Skin)"]
        H2["1. Native CLI Process<br/>(Claude SDK / Codex RPC / Pi RPC / Agy ACP)"] --> B2["2. Native Binding + Tolerant Decoder<br/>(Floor Version Policy + Precision Secret Redaction)"]
        B2 --> S2["3. Durable Runtime & SQLite Stores<br/>(sage-acp-runtime + sage-acp-store + sage-workbench-store)"]
        S2 --> VM["4. Layer-4 View-Model Crate + Layer-5 Service<br/>(crates/sage-ui-model on AcpChatPage/ProjectionDeltaV1 -> sage-acp-service)"]
        VM --> UI["Thin Renderer Skin<br/>(React/Tauri today; GPUI spike tomorrow)"]
    end
```

### 2.2 Code-Verified Audit of Specific Redundant / Brittle Guardrails (HEAD `b9e6a7ba8`)

| # | Location | Current Behavior | Impact | Target Disposition |
|---:|---|---|---|---|
| **G1** | `crates/sage-acp-protocol/src/codex_compatibility.rs:41-50` + `codex_proven_builds.json` | Exact-string build allowlist (`0.146.0`, `0.167.0`, `0.167.1`, `0.170.0`). Any newer Codex release returns all-`false` `CodexCapabilities`. | Every Codex auto-update (e.g., `v0.175.0`) silently strips users to `Read-only` and disables steer, fork, compact, review, goals, model list, resume, browser MCP, child transcripts, and native turn policy. | **Replace runtime lookup with floor policy** (`min = 0.167.0`, `tested = 0.170.0`) inside `observed_capabilities` / `codex_build_policy` (deliberate owner reversal of `codex_compatibility.rs:1-2`, guarded by `IngressError::TurnAccessRefused`). Keep `codex_proven_builds.json` strictly for CI wire evidence. |
| **G2** | **8 call sites across 5 crates:** `characterisation.rs:23`, `registry/access.rs:45`, `degrade.rs:81`, `turn_policy.rs:27`, `state/goal.rs:42`, `service/child_transcript.rs:136`, `registry/record/browser_mcp.rs:8`, `sage-acp-store/src/store/history_sessions.rs:115` | All 8 sites gate on `observed_capabilities` (directly or via `speaks_pinned_protocol` → `protocol_capabilities` parsing persisted SQLite `codex-app-server-observed-<ver>` identities). | Fixing only 3 sites would leave `0.175.0` users without turn policy, goals, child transcripts, browser MCP notices, or permission requests on resumed sessions. | **Route all 8 sites through one single `codex_build_policy(version)` function** by updating `observed_capabilities` in `sage-acp-protocol::codex_compatibility` (keeps persisted SQLite `codex-app-server-observed-<ver>` sessions automatically healed too). Keep managed-packet `PINNED_PROTOCOL_IDENTITY` unchanged. |
| **G3** | `crates/sage-acp-core/src/access_policy.rs:3,219`, `crates/sage-acp-core/src/lib.rs:60`, `crates/sage-acp-store/src/store/history_sessions.rs:118` | `CODEX_ASK_NATIVE_APPROVAL_PROVEN: bool = false` permanently hid `Ask each time` and disabled `permission_requests_supported` for Codex. **Done:** it is now `true`, see `harness-codex-surface.md` section 4. | Users cannot select `Ask each time` on Codex even if native approvals work. | **Audit & verify on Akaza**; if live/replay approval callbacks pass, enable across both `access_policy.rs` and `history_sessions.rs` (otherwise keep explicitly documented). |
| **G4** | `crates/sage-binding-codex/src/incoming/notifications.rs:56-107` (and triage of 115 `IngressError::Malformed` sites) + Claude `sdk/bridge/inbound.rs:109` | Strict `ok_or(IngressError::Malformed)?` on **known-but-ignored** notifications (`remoteControl/status/changed`, `thread/status/changed` `activeFlags`); `Malformed → AdapterRuntimeError::Frame → teardown = true`. Claude `initialize` fails frame if `available_commands(reply)` drifts. *(Unknown Codex methods already degrade at `notifications.rs:328-331`.)* | Trivial upstream metadata changes on ignored notifications kill live Codex sessions; Claude command-catalog schema tweaks kill `initialize`. | **Triage all 115 Codex `Malformed` sites:** keep identity/correlation/security fail-closed; downgrade ignored-notification & optional metadata shape errors to `IgnoredLate` + `record_unprojected`. Make Claude `initialize` `available_commands` degrade to empty catalog with a warning. |
| **G5** | **Two gates:** `crates/sage-acp-core/src/redaction/text.rs:136-147` (first!) + `crates/sage-acp-core/src/redaction/command.rs:33-37` (second!) + `command_summary.rs:46-57` across **10 production callers in 3 bindings** | `redact_with` (`text.rs:136-147`) rejects **any** command containing an absolute path before `command::redact` even runs, returning `CommandSummaryError::Hidden`. | Blanks Claude approval cards AND tool rows (callers use `.ok()`), and causes Pi `bridge/files.rs:101` to refuse edits (`Refusal::Undisplayable`). | **Update both gates (`text.rs:136-147` and `command.rs:33-37`):** apply **lexical workspace-root prefix stripping** + `HomePrefix::shorten` (`~/...`), keep strict secret redaction, and keep `Hidden` for non-workspace, non-home paths (`/tmp`, `D:\...`, UNC) unless owner explicitly chooses `[path]`. Amend `docs/harness-render-contract.md:76`. |
| **G6** | `crates/sage-acp-core/src/redaction/diagnostic.rs` & `paths.rs` | **[Probe-verified defects]:** (a) Any sensitive query key blanks the **entire** URL (`https://docs.x.ai/...?api_key=sk-...` → `[redacted]`); (b) path-embedded credentials (Slack/Discord webhooks, Telegram `/bot<id>:<token>/`) **leak verbatim**. *(Ordinary URLs already survive all 4 modes; Pi's `See: [path] [path]` is unreproduced and requires raw Akaza log capture first.)* | Loses readable documentation links when query params trigger redaction, AND leaks real webhook/bot secrets in diagnostics! | **Fix both verified C18 defects** (value-only query redaction + path-embedded webhook/bot secret detectors with `corpus_data.rs` canaries). Capture raw Akaza Pi error text before touching `[path]` handling (if local paths, apply `HomePrefix::shorten`). |
| **G7** | `crates/sage-acp-runtime/src/process_driver/reader.rs:36-40,60` + `live_runner/drive.rs` + `observability.rs:9-19,131-142` | `reader.rs` always logs `WARN` even on expected shutdown. Separately, `ProtocolFailure` during idle comes from `failed()` in `drive.rs` (`reusable_stdout`, `retained`, or `ReaderTerminal::Io`), NOT stdout EOF (`Exited { code: None }`). | Noisy `WARN` logs on every clean stop; unconfirmed race may trigger `Recover` instead of `Park`. | **(1) Immediately downgrade `reader.rs:36,60` to `debug!`** (`finish()` already logs classified outcomes). **(2) Reproduce exact Akaza `live_runner.drive.*` checkpoint from logs**, then fix either via binding Tier-B tolerance or a `DriverMailbox` `shutdown_requested` latch consulted ONLY when `shutdown_requested && durable_completed` (preserving `observability.rs:131-142` green!). |
| **G8** | `crates/sage-acp-core/src/chat_title/prompt.rs:76-106` | Word-granular truncation can leave trailing unbalanced opening quotes/brackets (`Explain "why does the idle park`), and grapheme-cuts an over-long first identifier token mid-word (`prompt.rs-and`). | Awkward fallback titles with dangling quotes/delimiters. | **Trim trailing unbalanced openers** (`"`, `'`, `` ` ``, `(`, `[`, `{`) + fragment; drop over-long first token if a later word fits; **do NOT strip balanced backticks**. |
| **G9** | `crates/sage-workbench-store/src/settings_store/chat_access.rs` + `src-tauri/src/commands/acp/session_access.rs:100-134` + `src/features/chat/state/chatAccessDrafts.ts:47-58` + `crates/sage-acp-core/src/access_policy.rs:247-258` | Durable per-**session** access already exists (`chat_access_choices` + `chat_access_confirmations` with confirmation tokens), **but** (a) no pre-session chat-keyed row exists before session 1, and (b) Rust `turn_among` silently falls back to `ReadOnly` if Pi bridge is unavailable. | Either pre-session draft loss or silent Rust fallback causes Pi `Workspace edits` → `Read-only` reversion. | **Reproduce on Akaza to separate C23 vs. C24**, then: (1) add idempotent chat-keyed pre-session table in `settings_store/chat_access.rs` seeded via `carry_chat_access` (preserving confirmation tokens!), and (2) make `turn_among` fallback **loud** via `AccessDowngrade { chosen, applied, reason }`. |
| **G10** | `src/features/chat/acp/turns/acpTurnState.ts:236-243` | `editingFallback` suppresses itself only when `toolState === "inProgress"`, ignoring `pending` and `waitingForApproval`. | Renders duplicate `"Editing files"` rows directly above edit approval cards. | **Ship one-line TS fix + test immediately in WS-0**, then mirror exact rule in `crates/sage-ui-model` (WS-4). |

---

## 3. First-Class Native Harness Architecture

### 3.1 Floor-Based Version & Capability Policy (Zero Regressions, Zero Lockouts)

Today `characterise_against(reported, tested)` (`crates/sage-acp-core/src/release_version.rs:111-123`) has **no floor**: anything `< tested` returns `Uncharacterised`. Meanwhile Claude (`crates/sage-binding-claude/src/sdk/admission.rs:90-104`) uses a separate same-minor-line function (`< 2.1.300` → `Uncharacterised` refused as `VersionTooOld`; `2.1.x` non-prerelease → `Characterised`; newer → `NewerThanTested`).

To unify version classification **without regressing working builds or adding new launch lockouts**, add `characterise_floor(reported, min, tested)` to `crates/sage-acp-core/src/release_version.rs`:

```rust
pub fn characterise_floor(
    reported: &str,
    min: &str,
    tested: &str,
) -> HarnessCharacterisation {
    let (Some(found), Some(floor), Some(ceiling)) = (
        ReleaseVersion::parse(reported),
        ReleaseVersion::parse(min),
        ReleaseVersion::parse(tested),
    ) else {
        return HarnessCharacterisation::Uncharacterised;
    };
    // SemVer precedence (`ReleaseVersion::cmp`, `release_version.rs:92-103`) already
    // orders `0.167.0-rc.1 < 0.167.0`, so prereleases of `min` fall below the floor here.
    if found < floor {
        HarnessCharacterisation::Uncharacterised
    } else if found <= ceiling && !found.is_prerelease() {
        HarnessCharacterisation::Characterised
    } else {
        HarnessCharacterisation::NewerThanTested
    }
}
```

| Harness | `min` | `tested` | Unreadable / `< min` Behavior *(Preserved — No New Lockouts)* | `min <= v <= tested` (non-prerelease) | `> tested` (or prerelease `> min`) |
|---|---|---|---|---|---|
| **Codex (`codex-app-server`)** | `"0.167.0"` | `"0.170.0"` *(newest build with committed wire evidence in `codex_proven_builds.json`)* | Degrades to `Read-only` and still launches (`admission/record.rs:24`) | `Characterised` — full capabilities & modes (`0.167.0`, `0.167.1`, `0.170.0` stay green!) | `NewerThanTested` — **full capabilities & modes** (`0.175.0+` no longer stripped to `Read-only`!) |
| **Claude Code (`claude-code-sdk`)** | `"2.1.300"` | *(retains existing `sdk/admission.rs:90-104` same-minor-line rule; `2.1.319` is test/fixture-only)* | Refuses with `VersionTooOld` (`admission.rs:108-115`) | `Characterised` (`2.1.x` non-prerelease) | `NewerThanTested` — full native modes |
| **Antigravity (`antigravity-acp`)** | `"1.5.19"` | `"1.5.19"` *(current tested baseline; note `admitted_modes` already returns `ANTIGRAVITY_ACCESS_MODES` before reading `characterised`)* | Unchanged two-step: unreadable or `< 1.5.1` is **refused at admission** (`ANTIGRAVITY_MIN_VERSION`, `antigravity.rs:19,164-172` → `VersionUnreadable` / `VersionUnsupported`); `1.5.1 <= v < 1.5.19` is admitted as `Uncharacterised` | `Characterised` | `NewerThanTested` — full capabilities & modes |
| **Pi (`pi-rpc`)** | `"1.5.0"` (`BRIDGE_PI_VERSION`) | `"1.5.0"` | Unchanged: unreadable or `< 1.5.0` is **refused at native admission** (`native_admission.rs:62-73` → `VersionUnreadable` / `VersionUnsupported`); the separate bridge-install check (`bridge/install.rs:83`) still collapses to `PI_READ_ONLY` (C24) | `Characterised` | `NewerThanTested` — full capabilities & modes |
| **OpenCode (`opencode-acp`)** | `"1.18.21"` | `"1.18.21"` | Degrades (`Uncharacterised`) | `Characterised` | `NewerThanTested` — full capabilities & modes |

> [!IMPORTANT]
> **Explicit Policy Reversal & Security Safety Net (Codex):**
> `crates/sage-acp-protocol/src/codex_compatibility.rs:1-2` currently states *"Observed builds are admitted only by committed, schema-backed wire evidence. Release ordering never grants protocol capabilities."* Under Owner Decision D5 ("put an end to harness lockouts"), we **explicitly reverse that rule for builds `>= 0.167.0`**:
> 1. Replace the body of `observed_capabilities(reported_version)` (via exported `codex_build_policy(version) -> CodexCapabilities`) so **all 8 call sites across 5 crates** — `characterisation.rs:23`, `registry/access.rs:45`, `degrade.rs:81`, `turn_policy.rs:27`, `state/goal.rs:42`, `service/child_transcript.rs:136`, `registry/record/browser_mcp.rs:8`, and `sage-acp-store/src/store/history_sessions.rs:115` (including persisted SQLite `codex-app-server-observed-<ver>` session identities!) — return full `CodexCapabilities` for `>= 0.167.0` and all-`false` for `< 0.167.0` / unreadable.
> 2. Leave the curated managed-packet identity (`PINNED_PROTOCOL_IDENTITY`) unchanged for CI contract evidence.
>    - **Layering (Pass 2):** `codex_build_policy` lives in `sage-acp-protocol` (L1, depends only on `sage-core`), so it cannot call `sage_acp_core::ReleaseVersion` (L2). Move the dependency-free `ReleaseVersion` struct into `sage-acp-protocol` (e.g. `sage_acp_protocol::release_version`) and keep `pub use` in `sage-acp-core/src/lib.rs:236` so every existing import compiles unchanged. `characterise_floor` / `characterise_against` stay in `sage-acp-core`. Rewrite `codex_characterisation` (`characterisation.rs:22-30`) to `characterise_floor(v, "0.167.0", "0.170.0")`; otherwise a full-capability `0.175.0` would still report `Characterised`.
>    - **Required boundary tests:** `0.166.9`, `0.167.0-rc.1`, `latest` → `Uncharacterised` / all-`false`; `0.167.0`, `0.167.1`, `0.170.0`, `codex-cli 0.170.0+build.1` → `Characterised`; `0.168.0-alpha.1`, `0.170.0-rc.1`, `0.170.1`, `0.175.0` → `NewerThanTested` / full capabilities (also via a persisted `codex-app-server-observed-0.175.0` identity).
> 3. **Security safety net:** `WorkspaceWrite` / `FullAccess` remain protected post-hoc by `IngressError::TurnAccessRefused` (`crates/sage-binding-codex/src/incoming.rs:248-249` — refuses and terminates any turn Codex starts under unexpected access). WS-1 MUST add a `NewerThanTested` (`0.175.0`) regression test proving `TurnAccessRefused` still fires on mismatched turn access!

### 3.2 First-Class Native Integration Profiles (4 Primary Harnesses + Standard ACP)

Each harness stays native to its official SDK/CLI protocol and maps directly into `sage-acp-protocol::intent::NormalizedPayload` + `sage-acp-core::AdapterEvent`:

| Harness | Binding Crate | Native Wire Protocol | Targeted Hardening in Phase 1 |
|---|---|---|---|
| **Claude Code** | `crates/sage-binding-claude` | Official CLI `stream-json` SDK (`--output-format stream-json --input-format stream-json --include-partial-messages --permission-prompt-tool stdio`) | 1. Fix permission command display (`text.rs:136-147` + `command.rs:33-37` + 6 Claude callers) so workspace/home commands stay readable instead of `Hidden`.<br>2. Make `initialize` command-catalog parsing (`sdk/bridge/inbound.rs:109`: `available_commands(reply)`) degrade to empty catalog + warning instead of `BridgeError::Frame`. |
| **Codex** | `crates/sage-binding-codex` | Official `codex app-server` JSON-RPC 2.0 over stdio | 1. Route all 8 version-gating sites (5 crates) through `codex_build_policy` (`min 0.167.0` / `tested 0.170.0`) + add `NewerThanTested` `TurnAccessRefused` test.<br>2. Verify Codex native approvals on Akaza; if proven, enable `CODEX_ASK_NATIVE_APPROVAL_PROVEN` across `access_policy.rs` and `history_sessions.rs:118`.<br>3. Triage all **115 `IngressError::Malformed` sites** into fail-closed (identity/correlation/security) vs. Tier-B `IgnoredLate` (known-but-ignored notifications like `remoteControl/status/changed`, `thread/status/changed` `activeFlags`). |
| **Pi** | `crates/sage-binding-pi` | Official `pi --mode rpc` + bundled Sage JS extension bridge (`extension.mjs`) | 1. Reproduce Pi `Workspace edits` → `Read-only` reversion (separating pre-session draft loss vs. silent Rust `turn_among` fallback); fix both durable pre-session storage and loud `AccessDowngrade`.<br>2. Capture raw Akaza Pi `See: [path] [path]` string before editing diagnostic path handling; thread WS-3 permission path policy cleanly through `bridge/files.rs:101` & `tool_output.rs:190`. |
| **Antigravity (`agy`)** | `crates/sage-binding-acp` | Official `agy acp` (ACP JSON-RPC over stdio) | 1. Keep existing tolerant `ToolCategory::from_wire` (`Other` fallback already implemented) and thread WS-3 permission path policy through `translator/permission_text.rs:92` & `tool_input.rs:121`.<br>2. Document CI binary/auth prerequisite before adding `agy acp` to `.github/workflows/harness-protocol.yml`; move Claude/Codex/Pi + OpenCode/Custom ACP wire drift checks to daily cadence immediately. |
| **OpenCode & Custom ACP** | `crates/sage-binding-acp` | Standard ACP JSON-RPC | Shared `StandardAcpRuntime`, capability-driven from `initialize`. Inherits all `sage-binding-acp` upgrades automatically. |

### 3.3 The Two-Tier Wire Tolerance Rule & Scope Discipline

Because all four bindings decode inbound upstream frames via manual `serde_json::Value` walks (and **zero** inbound upstream wire structs use `#[serde(deny_unknown_fields)]` today), we drop the unnecessary `deny_unknown_fields` policy lint and the high-churn `HarnessAdapter` trait split (currently 73 methods, only 6 required, with `NativeRuntime<T: TitleLane, C: CatalogLane>` already separating lanes) from Phase 1. Instead, WS-2-lite focuses strictly on the **high-ROI wire resilience rule**:

1. **Fail Closed (Security, Memory & Identity Invariants):** Frame size limit, NUL bytes in a frame, an id or a path, UTF-8, JSON syntax, batch rejection, session/turn/request correlation & identity mismatch, mandatory permission-deny egress failure (`MandatoryDenyTeardown`), and unexpected turn access (`TurnAccessRefused`).
2. **Degrade Cleanly to `IgnoredLate` / `Unsupported` (Additive & Ignored Upstream Drift):** Unknown notification methods (already handled in Codex `notifications.rs:328-331` and Claude `inbound.rs:47`), malformed optional fields inside **known-but-ignored** notifications (e.g., Codex `remoteControl/status/changed`, `thread/status/changed` `activeFlags`), and drifted optional discovery catalogs (e.g., Claude `initialize` `available_commands`).
3. **Take Out of Shown Text:** NUL characters in output, answers, plans, labels and error messages, before secrets are redacted (`without_zeros`). One between the single characters of UTF-16 text is dropped, any other becomes a space, so a secret is found in both.

*(Optional doc-only grouping comments inside `crates/sage-acp-core/src/adapter/model.rs` are allowed if helpful, but zero trait-splitting churn across 10 `impl HarnessAdapter` types in Phase 1.)*

---

## 4. Precision Redaction, Lifecycle Accounting, Titles & Access Durability

### 4.1 Permission Command Sanitization (Both Gates + Lexical Root Stripping + All 10 Callers)

- **Verified double gate:**
  1. **First gate:** `crates/sage-acp-core/src/redaction/text.rs:136-147` (`redact_with`) tokenizes with `shell::shell_tokens` and returns `Err(ContractError::ForbiddenContent { field: "permissionCommand" })` if **any** token contains an absolute path (or has unbalanced shell quotes) **before** `command::redact` ever runs.
  2. **Second gate:** `crates/sage-acp-core/src/redaction/command.rs:33-37` repeats the absolute-path rejection for `PathMode::Permission`.
  3. **10 production callers across 3 bindings** (exact census at `b9e6a7ba8`; the only other call is the `cfg(test)` corpus harness `redaction/corpus.rs:263`; `sage-binding-codex` does not call it): Claude (`runtime_translate_permission_text.rs:26`, `_permissions.rs:124`, `_subagents.rs:179,183`, `_turn.rs:71,77`), ACP (`translator/permission_text.rs:92`, `translator/tool_input.rs:121`), Pi (`bridge/files.rs:101` — maps *any* error to `Refusal::Undisplayable`, refusing the edit outright — and `runtime/support/tool_output.rs:190`). Most tool-row callers use `.ok()`, so `Hidden` silently blanks tool-row command labels too.
- **New contract (`sanitize_command_summary_with_roots(command: &str, workspace_roots: &[&Path])`):**
  1. **Lexical prefix stripping (zero filesystem I/O on the ingest path — never `ResourceMapper::map_existing`):** For each shell token containing an absolute path in `PathMode::Permission`, normalize separators lexically, collapse `.` / `..` components, compare Windows drive/UNC prefixes case-insensitively (stripping `\\?\` verbatim prefixes), and check that the result stays **strictly under** an admitted workspace root (a token that escapes via `..` is treated as outside the workspace and falls through to rules 2–3). If so, rewrite that token to its clean workspace-relative path (`.` or `crates/sage-acp-core/src/characterisation.rs`).
  2. **Home-directory shortening (`~/...`):** If the absolute path is outside the workspace but inside the user's home directory, shorten it via existing `HomePrefix::shorten` (`crates/sage-acp-core/src/redaction/home.rs:144`, already used in prose redaction at `prose.rs:42`). **Explicitly amend `docs/harness-render-contract.md:76`** to document that `~/...` home-shortened tokens are permitted in permission/prose summaries (while raw OS usernames and raw absolute paths remain forbidden).
  3. **Explicit policy for non-workspace, non-home absolute paths (`/tmp/build`, `D:\work\client\notes.txt`, UNC):** **Fail closed (`CommandSummaryError::Hidden`)** — never substitute `[path]` in a permission prompt where the user would approve `rm -rf [path]` blind! *(Owner can override this to `[path]` later if desired, but default is fail-closed.)*
  4. **Unchanged secret safety:** Full credential/PEM/Bearer/env-assignment/userinfo redaction runs on every token; exhausted secret scans, unbalanced quotes breaking tokenization, NUL bytes, and >64 KiB commands stay fail-closed (`Hidden` / `Undisplayable` / `TooLong`).
  5. **Thread lexical workspace roots through all 10 callers** (including Claude's `displayable_command` and Pi's `bridge/files.rs:101`, preserving `Refusal::Undisplayable` only when a command actually fails the revised contract). Keep `sanitize_command_summary(command)` as a zero-root convenience wrapper that still supports home-shortening.

### 4.2 Diagnostic Redaction: Verified URL Secret Fixes + Capture-First Pi Audit

Empirical probing (§8.1, C17–C18) proved that ordinary `http://` / `https://` URLs **already pass untouched** through all 4 redaction modes (`paths.rs:230`), while exposing two **real** bugs:
1. **Capture-first rule for Pi's `See: [path] [path]`:** Do **not** guess at URL regex changes to fix Pi's error display. First capture the raw Akaza Pi error string from Pi's session JSONL or SQLite item and add it as a failing test in `crates/sage-acp-core/src/redaction/diagnostic/tests.rs`. If it names local files under `$HOME` (e.g., `~/.pi/agent/...` expanded to `C:\Users\<user>\.pi\...`), apply `HomePrefix::shorten` in `PathMode::Diagnostic` before `[path]` fallback.
2. **Verified Fix A — Query-value-only redaction (C18a):** When an `http(s)://` URL has a sensitive query parameter (e.g., `https://docs.x.ai/guide?api_key=sk-123` or `https://example.com/a?redirect=/home/x`), redact **only the sensitive query value** (`https://docs.x.ai/guide?api_key=[redacted]`) rather than blanking the entire URL to `[redacted]`.
3. **Verified Fix B — Path-embedded secret detectors (C18b, Security Fix):** Add detectors + `corpus_data.rs` canaries so path-embedded credentials **never leak** in diagnostics or prose:
   - Slack webhooks (`https://hooks.slack.com/services/T.../B.../<secret>` → `https://hooks.slack.com/services/[redacted]`)
   - Discord webhooks (`https://discord.com/api/webhooks/<id>/<token>` → `https://discord.com/api/webhooks/[redacted]`)
   - Telegram bot URLs (`https://api.telegram.org/bot<id>:<token>/...` → `https://api.telegram.org/bot[redacted]/...`)

### 4.3 Idle-Park Lifecycle: Log Hygiene Now + Reproduction-Gated State-Machine Fix

1. **Immediate log-level cleanup (WS-0):** Unconditionally downgrade `crates/sage-acp-runtime/src/process_driver/reader.rs:36-40` (`ACP child root exit observed`) and `reader.rs:60` (`ACP stdout EOF observed`) from `tracing::warn!` to `tracing::debug!`, because `live_runner/shutdown.rs` (`finish()`) already logs the classified intentional vs. failure outcome with full diagnostics.
2. **Reproduction-gated state-machine fix (WS-3):** Because stdout EOF maps to `TreeExit::Exited { code: None }` (not `ProtocolFailure`) and idle parking enqueues `WorkerCommand::Shutdown` before closing stdin, **first capture the exact Akaza log line** identifying which checkpoint fired (`live_runner.drive.reusable_stdout`, `live_runner.drive.retained`, or `ProcessExit` in `Reusable`) and its `protocol_failure_reason`:
   - If caused by a **rejected late idle stdout frame**, fix it at the binding via WS-2-lite Tier-B tolerance (`IgnoredLate`) and add a `process_driver` regression test.
   - If caused by a **process-tail event dequeued ahead of `WorkerCommand::Shutdown`**, add a `shutdown_requested: AtomicBool` latch on `DriverMailbox` (set synchronously when `host.shutdown(...)` enqueues `WorkerCommand::Shutdown`, or prioritize `Worker` envelopes) consulted by `failed()` / `failed_with_exit()` **only when `shutdown_requested && durable_completed`**, routing cleanly to `TreeExit::Cancelled` → `ShutdownObservability::Intentional` → `ZeroProcessDisposition::Park`.
   - **Hard invariant preserved:** `an_unsolicited_exit_after_a_completed_turn_recovers_instead_of_parking` (`observability.rs:131-142`) MUST remain green for exits when no shutdown is in flight, and `durable_cancelled` continues to resolve to `Retain` (not `Park`).

### 4.4 Token-Safe Fallback Chat Titles (`crates/sage-acp-core/src/chat_title/prompt.rs`)

- **Verified behavior:** `prompt_title` (`prompt.rs:76-106`) is word-granular; only an over-long first word is grapheme-cut (`:92-103`). Balanced backticks (`Run \`cargo test -p sage-acp-core --lib\``) already render cleanly.
- **Exact fix:**
  1. **Do NOT strip balanced inline backticks.**
  2. When truncation occurs at a word boundary, check for unclosed opening delimiters (`"`, `'`, `` ` ``, `(`, `[`, `{`) introduced by the truncated tail and trim the dangling delimiter (or drop the trailing dangling opened fragment). Count a quote as an opener only at a word start, so in-word apostrophes (`don't`, `Pi's`) are never treated as unbalanced.
  3. If the first word alone exceeds `TITLE_CHARS` (would be grapheme-cut mid-identifier) and a subsequent shorter word fits, prefer dropping the over-long leading token or cleanly truncating at a separator rather than slicing mid-identifier (e.g., avoiding `prompt.rs-and`).

### 4.5 Durable Per-Chat Access Mode & Loud Downgrade (Extends Existing Store)

- **Verified existing architecture:** Durable per-**session** access already lives in SQLite (`chat_access_choices` and `chat_access_confirmations` in `crates/sage-workbench-store/src/settings_store/chat_access.rs:16-34`), propagated across sessions via `carry_chat_access` (`src-tauri/src/commands/acp/session_access.rs:100-134`), with a **mandatory native confirmation-token gate** (`prepareChatAccess` → `grantChatAccess`, `session_access/chat.rs:235-286`) for permissive modes.
- **Step 1 — Reproduce Pi reversion on Akaza:** Capture logs distinguishing **C23** (pre-session draft lost between `startSession` and failed `activateSession` / Turn 1) vs. **C24** (Rust `turn_among` silently falling back to `PI_READ_ONLY` because `bridge::install::installed(version)` errored or `!runs_tested_features()`).
- **Step 2 — Harden both gaps without bypassing security:**
  1. Add an idempotent `CREATE TABLE IF NOT EXISTS chat_draft_access_choices (chat_id TEXT PRIMARY KEY ..., binding_id TEXT NOT NULL, mode TEXT NOT NULL, chosen_at INTEGER NOT NULL)` inside `crates/sage-workbench-store/src/settings_store/chat_access.rs` (matching that module's idempotent DDL style: `STRICT`, `CHECK` length bounds, and a row cap like `MAX_CHAT_ACCESS_CHOICES`) so a chat's pre-session access choice survives failed session creation/activation and is seeded into session 1 by `carry_chat_access` — **requiring the existing confirmation-token flow whenever a permissive mode is selected**. Confirmation tokens stay **session-keyed** (`chat_access_confirmations.session_id`, `prepare_chat_access(session_id, ..)`). The draft row records only the chosen mode. A non-permissive draft is written straight to session 1; a permissive draft is applied to session 1 only through `prepare` → native dialog → `grant`, exactly as `applyChatAccessDraft` does today (`sessionAccessActions.ts:115-123`). A draft never writes a permissive `chat_access_choices` row by itself.
  2. Replace silent fallback in `turn_among` (`crates/sage-acp-core/src/access_policy.rs:247-258`) with a typed result surfacing `Option<AccessDowngrade { chosen: SessionAccessMode, applied: SessionAccessMode, reason: AccessDowngradeReason }>` to the composer/view-model, so Sage **never** silently downgrades a chat to `Read-only` without explaining why.
  3. Once wired through `sage-ui-model` / Rust commands, retire `src/features/chat/state/chatAccessDrafts.ts`.

---

## 5. Pure-Rust View-Model Layer (`crates/sage-ui-model` at Layer 4)

### 5.1 Crate Placement, Dependency Graph & Honest SQLite Policy

Register `"sage-ui-model": 4` in **both** `scripts/cargo-layering-policy.mjs` (`CRATE_LAYERS`) AND `docs/architecture.md` §7, and add `"sage-ui-model"` to `NO_DIRECT_SQL_CRATES` in `scripts/cargo-layering-policy.mjs`:

- **Layer:** **L4** (peer of `sage-acp-runtime`; **strictly below** `sage-acp-service` L5 and `sage` L6).
- **Dependency direction (zero cycle!):** `sage-acp-service` (L5) and app shells (Tauri `sage` L6 today, `apps/sage-gpui` tomorrow) depend on `sage-ui-model` (L4). **`sage-ui-model` NEVER depends on `sage-acp-service`, `sage-acp-runtime`, `sage-binding-*`, `tauri*`, `wry`, `tao`, or `gpui`.**
- **Allowed workspace dependencies:** `sage-core` (L0), `sage-domain` (L1), `sage-acp-protocol` (L1), `sage-acp-core` (L2, minimal types only), `sage-acp-store` (L3 — projection types `AcpChatPage`, `TurnProjection`, `ItemProjection`, `ProjectionDeltaV1`), `sage-workbench-store` (L3 — workbench tab/record types).
- **Honest `rusqlite` / compile-time stance:** Because `sage-acp-store` and `sage-workbench-store` depend on `rusqlite` + `sage-db/store-sql` unconditionally, `sage-ui-model` has **zero direct `rusqlite` dependency** (enforced by `NO_DIRECT_SQL_CRATES`) and **forbids `rusqlite::Connection` anywhere in its public API** (pure functions over value structs only), while honestly acknowledging transitive `rusqlite` in Cargo's graph. *(Optional future optimization: extract `AcpChatPage`/`TurnProjection`/`ItemProjection`/`ProjectionDeltaV1` into an L1/L2 SQL-free `sage-acp-projection` crate if faster isolated UI-model test builds are needed later.)*
- **Module size rule (`AGENTS.md`):** Every production module stays focused and ordinarily **< 400 non-comment lines**.

### 5.2 Complete Ownership Boundary & Reconciled `TurnBlock` Contract

Every surface already present on `AcpChatPage` (`crates/sage-acp-store/src/projection.rs:398-438`) and `TurnProjection` is explicitly accounted for, using **`BoundedVec`** limits matching `AGENTS.md`:

| Owned by `crates/sage-ui-model` (Deterministic Pure Rust) | Owned by Renderer Skin (React Today, GPUI Tomorrow — Ephemeral Only) |
|---|---|
| **Full `ChatViewModel` projected from `AcpChatPage`:** Header (`title`, `forked_from`, `forked_from_turn_id`, `imported_history`), `sessions: BoundedVec<SessionViewModel, 32>`, `turns: BoundedVec<TurnViewModel, 20>`, `next_cursor`, `child_projection_epoch`, `goal: GoalState`, `usage: bool`, `session_config`, `restored_session_config`, `session_config_notice`, `session_surface`, `session_notices` (bounded by `SESSION_NOTICES_MAX`), `composer: ComposerViewModel`, `pending_approvals`, `active_review_summary`. | Uncommitted composer text buffer & caret/selection (0-latency typing). |
| **Per-Turn Reconciled `TurnBlock` List (one canonical enum, 21 variants):** `UserPrompt`, `UserImageAttachment`, `LiveThought`, `ThoughtSummary`, `ActivityRollup` (`MAX_TOOL_ROLLUP_ITEMS = 64`), `ToolRow`, `CollaborationRollup`, `SubagentActivityRef` (carrying `ActivityProjection.depth` & child link), `ApprovalCard`, `UserInputCard`, `PlanCard`, `Answer`, `AgentImage`, `ArtifactCard`, `BrowserOperationGroup` (respecting `browser_operations_collapsed`), `EditFallbackSpinner` (suppressed when ANY edit tool is `Pending | InProgress | WaitingForApproval`), `FileEditSummary` (with edit dispositions & workspace change flags), `SessionActivityBanner`, `CompactionNotice`, `ExtensionMessage`, `FailureBanner`. | Virtual list scroll offset, sticky-bottom tracking, measured row heights. |
| **Composer & Access State:** Active harness/model/effort, durable `SessionAccessMode` + candidates + loud `AccessDowngrade`, `ComposerDisabledReason`, send/steer/queue eligibility, pending approval/elicitation lock, attached context summaries, slash-command catalog. | Hover, focus rings, popover/menu/tooltip anchor geometry, CSS/GPU spring animations. |
| **Workbench Shell State (`workbench/`):** Active window mode (`Agent` / `Editor`), bounded visible chat pair (max 2), sidebar project/chat list + unread/busy badges, Editor File/Diff/Settings tab strip (zero `review` tab kind), right-pane `Changes`/`Preview` lens, Editor Review popover mode (`FloatingCard` / `RightDrawer` / `MinimizedPill` / `Hidden`). | Window bounds/splitter drag pixels during pointer move (committed on drop/debounce). |

### 5.3 Per-Turn Memoized Projection & Mapping onto Existing `ProjectionDeltaV1`

To avoid re-projecting 20 turns on every streamed token and to build directly on PR 9's append-only delta pipeline (`crates/sage-acp-store/src/store/projection_delta.rs`):

```rust
// crates/sage-ui-model/src/chat/mod.rs (illustrative contract)

/// Bounded, render-ready snapshot for a single visible Chat pane (projected from `AcpChatPage`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatViewModel {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub projection_revision: ProjectionRevision,
    pub child_projection_epoch: u64,
    pub header: ChatHeaderViewModel, // title, forked_from, forked_from_turn_id, imported_history
    pub current_session_id: Option<SageAgentSessionId>,
    pub sessions: BoundedVec<SessionViewModel, 32>,
    pub turns: BoundedVec<TurnViewModel, 20>,
    pub next_cursor: Option<PageCursor>,
    pub goal: sage_acp_core::GoalState,
    pub usage: bool,
    pub session_config: Option<sage_acp_protocol::session_config::SessionConfigOverlay>,
    pub restored_session_config: Option<RestoredSessionConfigView>,
    pub session_config_notice: Option<SessionConfigNoticeView>,
    pub session_surface: Option<sage_acp_protocol::intent::session_event::SessionSurfaceView>,
    pub session_notices: BoundedVec<SessionNoticeView, 16>,
    pub composer: ComposerViewModel,
    pub pending_approvals: BoundedVec<ApprovalCardViewModel, 16>,
    pub active_review_summary: Option<TurnEditSummaryViewModel>,
}

/// Stateful per-chat view-model projector (pure in-memory cache; zero I/O).
pub struct ChatViewModelCache {
    project_id: SageProjectId,
    chat_id: SageChatId,
    /// Keyed by `(SageTurnId, EntityRevision)` — unchanged turns are reused in O(1).
    turn_cache: BoundedTurnCache<20>,
    current: Option<ChatViewModel>,
}

impl ChatViewModelCache {
    /// Full page sync (initial load, pagination, structural session/turn change).
    pub fn apply_page(
        &mut self,
        page: &AcpChatPage,
        ctx: &ChatRenderContext,
    ) -> &ChatViewModel { /* re-projects only turns whose (id, revision) changed */ }

    /// Incremental streaming update directly from PR 9's `ProjectionDeltaV1`.
    /// Applies `item_appends` and updated `items` to the single active turn,
    /// re-projecting ONLY that turn and emitting a bounded `ChatViewModelDelta`.
    pub fn apply_delta(
        &mut self,
        delta: &ProjectionDeltaV1,
        ctx: &ChatRenderContext,
    ) -> Result<ChatViewModelDelta, DeltaMismatch> { /* O(1) turn update; Err triggers full page resync */ }
}
```

- **Ordering & coalescing contract (parity with today's `applyDeltaToPage`, `src/features/chat/acp/projection/acpProjectionDelta.ts:16-90`):** `apply_delta` returns `Err(DeltaMismatch)` (caller falls back to `apply_page`) when the delta's `project_id` / `chat_id` / `session_id` do not match the current page's current session, when `turn_id` is not on the page, when an `item_appends` entry names an unknown item, has an incomparable revision, or has an `offset` that does not equal the current text length, when an appended text exceeds 256 KiB, or when a `child_projection_epoch` bump affects an expanded child transcript. Items and appends whose revision is not newer than the cached one are skipped, not errors. `projection_revision` is adopted from the delta. Revision *gaps* are **not** mismatches by themselves, because store writes that emit no delta also advance `projection_revision`.
- **Safe `ChatIntent` contract (preserving idempotency, staleness & security gates):**
  - `ChatIntent::SendPrompt` MUST carry `client_intent_id: ClientIntentId`, `expected_projection_revision: ProjectionRevision`, `project_generation: ProjectGeneration`, `replace_head: bool`, `binding_id`, `model_id`, `effort`, `attached_context` — **and NEVER carries a raw unverified `access_mode` field that could bypass confirmation!**
  - Permissive access changes continue exclusively through the two-step native confirmation flow: `ChatIntent::PrepareAccessMode { session_id, binding_id, mode }` → returns native confirmation token → `ChatIntent::GrantAccessMode { session_id, binding_id, mode, confirmation_token }` (session-keyed, as today, and enforced by the service/shell). Before session 1 exists, `ChatIntent::DraftAccessMode { chat_id, binding_id, mode }` only records the choice in `chat_draft_access_choices` (§4.5); it grants nothing.

### 5.4 Incremental Adoption Without Dual-Ownership Limbo

- **Rule:** Never maintain parallel TS and Rust projection logic on the same runtime path.
  - **Single-owned across both Tauri and GPUI today (wired in `src-tauri`, TS reduced to a thin render adapter):** `access_mode` (`project_access_mode`), `workbench_split` (`reduce_agent_chat_split`), and `rail_status` (`project_chat_rail_status`, owning `status`, `attention`, `label`, and `live`, with a narrow TS fallback only when a side-chat overlay status differs or before the first status mirror arrives).
  - **Staged pure-Rust slices in `crates/sage-ui-model` for the in-process GPUI shell (`apps/sage-gpui`) — intentionally NOT dual-wired over async Tauri IPC:** `chat_turn` (`ChatViewModel` + `ChatViewModelCache::apply_page`/`apply_delta`), `composer` (`ComposerViewModel` / `project_composer_view`), and `editor_review` (`EditorReviewState` / `reduce_editor_review`). In Tauri/WebView, per-keystroke composer validation, client-side streaming delta/history merges (`acpProjectionDelta.ts` / `acpProjectionMerge.ts`), and synchronous transient review popovers cannot delete their TS reducers across async IPC without introducing dual-ownership drift or startup bundle bloat. Keeping them pure and black-box contract-tested in Layer-4 `sage-ui-model` gives `apps/sage-gpui` immediate zero-IPC single-owner view models while keeping Tauri's WebView single-owned with zero dead IPC payloads.
- **Portable `src-tauri/src/` extraction (WS-5):** Extract the remaining ~6,030 prod LOC of Tauri-free Rust (`editor/`, `harnesses/`, `harness_discovery/`, `workbench/`, root `project_registry.rs` and `settings_store.rs`, plus PTY/editor-watch cores split out of `user_terminal/` and `editor_runtime/`) into `crates/`.

---

## 6. Sequenced Implementation Workstreams (Akaza + Cross-OS CI)

Execution starts **only after** Claude Opus 5.5 High gives explicit **GTG** in Section 9.

> [!NOTE]
> **Concurrency & Checkout Rule (`AGENTS.md`):** Because `AGENTS.md` requires *"one active production-code writer per checkout"* and several workstreams touch shared crates (e.g., `sage-binding-*`, `sage-acp-core`, `sage-acp-service`), any streams run in parallel MUST execute in **isolated git worktrees** and merge cleanly in dependency order — we do **not** claim file-disjointness inside a single checkout.

```mermaid
flowchart LR
    WS0["WS-0: Immediate Quick Wins<br/>(G10 1-liner, reader.rs debug!, 5 UI fixes)"] --> WS4
    WS1["WS-1: Codex Floor Policy<br/>(all 8 sites / 5 crates + TurnAccessRefused)"] --> WS4["WS-4: Layer-4 sage-ui-model<br/>(AcpChatPage + ProjectionDeltaV1 + Access)"]
    WS2["WS-2-lite: Tier-B Wire Tolerance<br/>(115 Codex Malformed + Claude init + Daily CI)"] --> WS4
    WS3["WS-3: Precision Redaction,<br/>Repro-Gated Idle Park & Titles"] --> WS4
    WS4 --> WS5["WS-5: Workbench View-Model &<br/>src-tauri Portable Extraction"]
    WS5 --> WS6["WS-6: Committed Akaza Baselines,<br/>4-Harness Dogfood & Cross-OS CI Gate"]
```

### Workstream 0 (`WS-0`): Immediate Quick Wins (Zero Refactor Coupling)
- **Goal:** Ship immediate, low-risk fixes for verified user-visible UI bugs and log noise right away without waiting for `sage-ui-model`.
- **Files:**
  - `src/features/chat/acp/turns/acpTurnState.ts:241` + test (G10: suppress `editingFallback` for `pending` and `waitingForApproval` edit tools, not just `inProgress`).
  - `crates/sage-acp-runtime/src/process_driver/reader.rs:36-40,60` (unconditionally downgrade `ACP child root exit observed` and `ACP stdout EOF observed` to `tracing::debug!`).
  - Remaining 5 Akaza UI polish defects (verify exact owner files before editing): `src/features/chat/acp/turns/TurnEditSummary.tsx` & `edited-files-card.css` (composer bottom clearance), `src/styles/global.css:211` (light-theme user bubble contrast), `EditorChatPopover` chip wrapping, `SettingsResourcesPage.tsx` (1–2 sample chart block rendering), and disambiguated `Configure` / `Set active` ARIA labels.
- **Gates:** `npm run check`, `cargo test -p sage-acp-runtime`, interactive live desktop check (desktop + narrow widths, Dark + Light themes, screenshots).

### Workstream 1 (`WS-1`): Floor-Based Harness Version Policy & Codex Continuity
- **Goal:** End Codex `v0.175.0+` `Read-only` lockouts across all 8 gating call sites (5 crates) without regressing working `0.167.0`–`0.170.0` builds or weakening security.
- **Files / Crates:**
  - `crates/sage-acp-core/src/release_version.rs` (`characterise_floor`), `characterisation.rs` (rewrite `unproven_codex_releases_do_not_inherit_tested_features`), `access_policy.rs`, `lib.rs`
  - `crates/sage-acp-protocol/src/codex_compatibility.rs` (`codex_build_policy` + updated `observed_capabilities` body + tests), `codex_proven_builds.json`, and `ReleaseVersion` moved down into `sage-acp-protocol` with a `sage-acp-core` re-export (§3.1 layering note)
  - `crates/sage-binding-codex/src/{degrade.rs,turn_policy.rs,state/goal.rs,admission/record.rs}`
  - `crates/sage-acp-service/src/service/{registry/access.rs,child_transcript.rs,registry/record/browser_mcp.rs}`
  - `crates/sage-acp-store/src/store/history_sessions.rs:115,118`
- **Deliverables:**
  1. Implement `characterise_floor(reported, min, tested)` with Codex `min = "0.167.0"`, `tested = "0.170.0"` (keeping `0.167.0`/`0.167.1`/`0.170.0` `Characterised` and `0.175.0+` `NewerThanTested`). Keep Antigravity `1.5.19`, Pi `1.5.0`, OpenCode `1.18.21`, and Claude's existing `sdk/admission.rs` floor intact.
  2. Route all 8 Codex gating call sites (including persisted SQLite `codex-app-server-observed-<ver>` session identities) through `codex_build_policy` / `observed_capabilities`.
  3. Add explicit `NewerThanTested` (`0.175.0`) regression test proving `IngressError::TurnAccessRefused` still fires on mismatched turn access.
  4. Audit Codex native approvals on Akaza; update `CODEX_ASK_NATIVE_APPROVAL_PROVEN` across `access_policy.rs` and `history_sessions.rs:118` only if proven by live/replay evidence.
- **Gates:** `cargo test -p sage-acp-protocol -p sage-acp-core -p sage-acp-store -p sage-binding-codex -p sage-acp-service` + cross-OS CI green.

### Workstream 2 (`WS-2-lite`): Wire-Tolerant Native Decoding & Daily Drift CI
- **Goal:** Eliminate unnecessary fail-closed session teardowns on upstream additive/ignored wire drift across Codex and Claude (dropping `HarnessAdapter` split and `deny_unknown_fields` lint).
- **Files / Crates:**
  - `crates/sage-binding-codex/src/incoming/` (triage all 115 `IngressError::Malformed` sites; downgrade known-but-ignored notifications like `remoteControl/status/changed` and `thread/status/changed` `activeFlags` to `IgnoredLate` + `record_unprojected`)
  - `crates/sage-binding-claude/src/sdk/bridge/inbound.rs:109` (degrade drifted `initialize` `available_commands` cleanly instead of `BridgeError::Frame`)
  - `scripts/harness-wire/` + `.github/workflows/harness-protocol.yml` (move Claude/Codex/Pi + OpenCode/Custom ACP wire drift checks to daily cadence; document CI binary/auth prerequisite for `agy acp`)
- **Gates:** Wire-drift regression tests in `sage-binding-codex` and `sage-binding-claude` + `cargo test --workspace` + `npm run check:policy`.

### Workstream 3 (`WS-3`): Precision Redaction, Repro-Gated Idle Park & Fallback Titles
- **Goal:** Fix Claude hidden permission commands at both gates, fix verified URL query/path-secret defects (and capture-first Pi `[path]`), fix reproduced idle-park race, and fix unbalanced title quotes.
- **Files / Crates:**
  - `crates/sage-acp-core/src/redaction/{text.rs:136-147, command.rs:33-37, diagnostic.rs, paths.rs, corpus_data.rs}`, `command_summary.rs`, `docs/harness-render-contract.md:76`
  - All 10 production `sanitize_command_summary` callers across `sage-binding-claude` (6), `sage-binding-acp` (2), `sage-binding-pi` (`bridge/files.rs:101`, `tool_output.rs:190`)
  - `crates/sage-acp-core/src/chat_title/prompt.rs`
  - `crates/sage-acp-runtime/src/process_driver/` (after capturing exact Akaza `live_runner.drive.*` log!)
- **Deliverables:**
  1. Lexical workspace-root stripping + `HomePrefix::shorten` (`~/...`) at BOTH `text.rs:136-147` and `command.rs:33-37` across all 10 callers; keep `Hidden` for non-workspace, non-home paths; amend `docs/harness-render-contract.md:76`.
  2. Query-value-only URL redaction + Slack/Discord/Telegram path-embedded secret detectors with `corpus_data.rs` canaries; capture raw Akaza Pi error string before any diagnostic `[path]` change.
  3. Capture exact Akaza idle-park checkpoint; add failing `process_driver` test; fix via Tier-B tolerance or `DriverMailbox` `shutdown_requested` latch (preserving `observability.rs:131-142` green!).
  4. Trim trailing unbalanced delimiters in `prompt_title` without stripping balanced backticks.
- **Gates:** Full `sage-acp-core` redaction canary & regression suites + `sage-acp-runtime` `process_driver` tests + `cargo test --workspace`.

### Workstream 4 (`WS-4`): Layer-4 `crates/sage-ui-model` (Chat + Composer) & Access Durability
- **Goal:** Introduce Layer-4 `crates/sage-ui-model` (zero service edge, `BoundedVec`, per-turn memoization over `AcpChatPage` + `ProjectionDeltaV1`), extend existing durable access store with pre-session chat choices + loud `AccessDowngrade`, and wire React as a thin renderer.
- **Files / Crates:**
  - New crate: `crates/sage-ui-model/` (Layer 4 in `Cargo.toml`, `scripts/cargo-layering-policy.mjs` incl. `NO_DIRECT_SQL_CRATES`, and `docs/architecture.md` §7)
  - `crates/sage-workbench-store/src/settings_store/chat_access.rs` (add idempotent `chat_draft_access_choices`)
  - `crates/sage-acp-core/src/access_policy.rs` (`AccessDowngrade` typed fallback)
  - `crates/sage-acp-service/` + `src-tauri/src/commands/acp/session_access.rs` (preserve confirmation-token gate + idempotency/staleness fields in `send_chat_turn` + invoke `sage-ui-model`)
  - `src/features/chat/` (retire `chatAccessDrafts.ts`; replace TS turn/rollup reducers with thin `ChatViewModel` / `ChatViewModelDelta` rendering)
- **Deliverables:**
  1. Reproduce Pi reversion (C23 vs. C24), implement `chat_draft_access_choices` + `carry_chat_access` seeding + loud `AccessDowngrade`, keeping the native confirmation-token gate intact.
  2. Complete `ChatViewModel` / `TurnBlock` (all 21 reconciled block variants + all `AcpChatPage` surfaces + `BoundedVec`) and `ChatViewModelCache::apply_page` / `apply_delta` (per-turn memoized on `(turn_id, revision)`).
  3. Thin React renderer wiring deleting replaced TS reducers in the same PR, passing `harnessRenderParity.fixture.json` + multi-turn streaming/approval tests.
- **Gates:** `cargo test -p sage-ui-model`, `npm run check` (`cargo-layering-policy.mjs` proving L4 + 0 Tauri/direct-SQL deps), Vitest + Playwright UI tests, live Akaza check.

### Workstream 5 (`WS-5`): Workbench Shell View-Model & `src-tauri/` Portable Extraction
- **Goal:** Complete `WorkbenchShellViewModel` in `crates/sage-ui-model` and finish extracting the remaining ~6,030 prod LOC of portable Rust from `src-tauri/src/`.
- **Files / Crates:**
  - `crates/sage-ui-model/src/workbench/` (Agent/Editor mode, max-2 visible chat pair, File/Diff/Settings tab strip, Editor Review popover state)
  - `src-tauri/src/` → portable modules moved into `crates/` (`editor`, `harnesses`, `harness_discovery`, `workbench`, `project_registry`, `settings_store`, plus PTY/editor-watch cores split out of `user_terminal/` and `editor_runtime/`)
  - Thin React shell wiring deleting replaced TS tab/split reducers
- **Gates:** `cargo test --workspace`, `cargo clippy --workspace --all-targets`, `npm run check`, live desktop verification.

### Workstream 6 (`WS-6`): Committed Evidence, Live 4-Harness Akaza Gate & Cross-OS CI Sign-Off
- **Goal:** Commit raw performance evidence (including a **like-for-like idle** Tauri baseline for Phase 2 GPUI kill criteria), prove all fixes live across all 4 harnesses on Akaza, and verify **Windows + macOS + Linux CI** green before launching Phase 2 (`apps/sage-gpui`).
- **Verification Protocol:**
  1. **Cross-OS CI Gate (D1 P0):** Existing GitHub Actions matrix passes cleanly for all touched crates — `ci.yml` Rust tests/checks on **`ubuntu-latest`** AND `main.yml` (which calls `rust.yml` with `runners: ["windows-latest","macos-latest"]`) on **`windows-latest`** and **`macos-latest`**. `main.yml` runs only on pushes to `main` (plus nightly/manual runs), so each Phase 1 PR that touches Rust must run it on its branch before merge (`gh workflow run main.yml --ref <branch>`) and paste the result into the PR.
  2. **Committed Baselines (`docs/performance/`):** Commit raw Akaza capture (per-PID Private bytes, startup marks) for BOTH:
     - **Idle Tauri baseline** (Agent mode, 0 browser tabs, 0 running turns — the like-for-like baseline for Phase 2 GPUI kill criteria);
     - **Active 5-chat, 4-harness baseline** (Claude Code, Codex `v0.175.0+`, Pi, Antigravity `agy`).
  3. **Live 4-Harness Akaza Dogfood Matrix:**
     - **Claude Code:** readable workspace-relative/home-shortened approval command (NOT hidden) + single `"Editing files"` row + unclipped `Mark reviewed`/`Needs follow-up`.
     - **Codex (`v0.175.0+`):** admitted as `NewerThanTested` with full capabilities & access modes (`TurnAccessRefused` verified), clean fallback titles with zero unbalanced quotes, clean streaming.
     - **Pi:** Turn 1 failure / retry preserves `Workspace edits` (or surfaces explicit `AccessDowngrade`), clean diagnostic error text with zero secret leaks.
     - **Antigravity (`agy`):** clean multi-turn streaming, steer, and tool rendering.
     - **Idle park & wake:** park idle chat → `0` spurious `WARN` / `ProtocolFailure`, clean wake on Turn 2.

---

## 7. Risks, Guardrails & Explicit Non-Goals

| Risk | Mitigation |
|---|---|
| **Secret leakage while adjusting `PathMode::Permission` / `PathMode::Diagnostic`** | Keep all credential/PEM/Bearer/token/userinfo scanners 100% fail-closed; keep `Hidden` for non-workspace, non-home paths; add path-embedded Slack/Discord/Telegram secret detectors; expand `corpus_data.rs` with mixed path+secret cases asserting behaviour per mode. Example: `cd <workspace-root> && curl -H "Authorization: Bearer x" https://api.example.com?token=y` is wholly `Hidden` today; after WS-3 root stripping it shows `cd . && curl -H [redacted] [redacted]`. It becomes `… https://api.example.com?token=[redacted]` only if the C18a value-only query redaction is deliberately extended to `PathMode::Permission`, with its own canary. |
| **Bypassing permissive access confirmation security gate** | `ChatIntent::SendPrompt` never accepts an unconfirmed `access_mode`; permissive mode grants remain strictly behind `PrepareAccessMode` → `GrantAccessMode` with native confirmation tokens in `chat_access_confirmations`. |
| **Dual-ownership limbo between `crates/sage-ui-model` and React TS reducers** | Every `sage-ui-model` slice MUST delete or reduce the corresponding TS reducer in the same PR. |
| **Regressing working Codex builds or weakening sandbox safety** | Floor policy (`min 0.167.0`, `tested 0.170.0`) keeps `0.167.0`/`0.167.1`/`0.170.0` `Characterised`, promotes `0.175.0+` to `NewerThanTested`, and locks `IngressError::TurnAccessRefused` via a dedicated `NewerThanTested` regression test. |

**Explicit Non-Goals for Phase 1:**
- **No GPUI crate additions or windowing code** until WS-0..WS-6 pass both Akaza dogfooding and Windows/macOS/Linux CI.
- **No `HarnessAdapter` trait split or `deny_unknown_fields` lint** in Phase 1 (low-ROI churn).
- **No CEF sidecar implementation** in Phase 1 (browser engine decision stays decoupled for Phase 2 Spike B).
- **No breaking changes to `AGENTS.md` product invariants** (max 2 visible chats in Agent mode, single File/Diff/Settings tab strip in Editor mode, 200k walk cap, bounded WebView lists, zero generic shell/fs IPC).

---

## 8. Independent Audit & GTG Sign-Off — Rev 1 (Claude Opus 5.5 High)

> [!CAUTION]
> **VERDICT: REVISE.** Do not start WS-1..WS-6 from this draft. The direction is right: backend first, keep the security guardrails, remove the friction ones, and put one Rust owner on presentation state. But five load-bearing parts of the spec are wrong when checked against the code at `b9e6a7ba8`:
> 1. **WS-1:** the version model cannot be built as written, and it would take Codex builds that work today down to Read-only.
> 2. **WS-3 permission redaction:** the planned fix changes the second of two gates, so commands would still be hidden.
> 3. **WS-3 diagnostic redaction:** an empirical probe disproves the stated URL root cause.
> 4. **WS-3 idle park:** the race is misdiagnosed, and the proposed atomic flag would only change log levels.
> 5. **WS-4:** the crate graph contradicts itself and contains a cycle. The "durable access mode" design also ignores the durable store and confirmation-token security gate that already exist.
>
> Each needs a bounded rewrite, not a re-think (§8.4). Once §8.4 is applied, WS-1 (as corrected) and the non-redaction parts of WS-3 (titles, log levels) are GTG. WS-2 should be cut down. WS-4/WS-5 need a revised §5 before execution.

### 8.1 Method

- **Repository:** every file path, line range, symbol, schema, and policy claim in §§2–7 was re-read at HEAD `b9e6a7ba8` with `git grep` and direct file reads. Call-site censuses covered `crates/`, `src-tauri/src/`, and `src/`.
- **Empirical probe:** a throwaway binary outside the checkout (`scratch/probe`, path dependency on `crates/sage-acp-core`, built `--offline` against the repository `Cargo.lock`) called the real public functions `sanitize_diagnostic_text`, `reply_text`, `redact_prose_hiding_paths`, `redact(.., Mode::CommandOutput)`, `sanitize_command_summary`, and `prompt_title` on 30+ inputs. No production or test code was changed. Results are quoted below as **[probe]**.
- **Not verified:** the live Akaza numbers (`25.1 MB` / `346.3 MB` / `371.4 MB` / `3,543 ms`) and the 12-bug list. No measurement artifact or raw log for them is committed (`git grep` finds none outside `docs/specs/`). They are treated as owner-reported.

### 8.2 Code-Verified Factual Corrections

| # | Spec claim (section) | Verified fact at `b9e6a7ba8` | Severity |
|---:|---|---|---|
| C1 | §3.1: a "three-state model already documented in `release_version.rs:1-3`" with `min_supported` and `tested_baseline`; `>= min && <= tested → Characterised` | `characterise_against(reported, tested)` (`release_version.rs:111-123`) has **no floor at all**. `== tested → Characterised`, `> tested → NewerThanTested`, and **`< tested → Uncharacterised`**. No `HarnessVersionPolicy`/`min_supported` exists. The table row 3 is an **off-by-one**: with `tested_baseline = 0.175.0`, every Codex build that has evidence today (`0.167.0`, `0.167.1`, `0.170.0` in `codex_proven_builds.json`) would fall to `Uncharacterised`, and so to `admitted_modes(.., characterised=false)` = Read-only (`access_policy.rs:157-161`). WS-1 as written **regresses** working Codex installs. | **Blocking** |
| C2 | §3.1: Antigravity `min_supported = "1.5.1"` "already uses `characterise_against`" | Antigravity uses `characterise_against(v, "1.5.19")` (`characterisation.rs:36-38`). Its own test asserts **`1.5.1` → `Uncharacterised`** (`characterisation.rs:145-150`). The `1.5.1` floor is invented. (Antigravity's native access modes ignore characterisation anyway: `admitted_modes` returns `ANTIGRAVITY_ACCESS_MODES` before reading `characterised`, `access_policy.rs:115-133`.) | High |
| C3 | §3.1: Claude "already follows this model" with `tested_baseline = 2.1.319` | Claude uses its own function (`sdk/admission.rs:90-104`): `< 2.1.300 → Uncharacterised`, and **same minor line as the minimum** (`2.1.x`, non-prerelease) → `Characterised`, else `NewerThanTested`. `2.1.319` exists only under `cfg(test / test-support / fixture)` (`admission.rs:19-24`) and plays **no** runtime role. Today there are two different version algorithms, not one. | Medium |
| C4 | §3.1 table: Unreadable / `< min` → "Refuse launch" | Only Claude refuses (`VersionUnreadable`/`VersionUnsupported` → `VersionTooOld`, `admission.rs:60-70,108-115`). An Uncharacterised Codex **degrades to Read-only and still launches** (`admission/record.rs:24`); an empty version is `IndependentAdmission`. A uniform "refuse launch" row would **add** lockouts, which contradicts the spec's own "zero artificial lockouts" principle. | High |
| C5 | §2.2 G1/G2, WS-1: the exact-build gate lives in "**3 places**" (`characterisation.rs`, `registry/access.rs`, `degrade.rs`) | **8 gating call sites in 5 crates.** `observed_capabilities(..)` is read at `characterisation.rs:23`, `registry/access.rs:45`, `degrade.rs:81`, **`turn_policy.rs:27`** (turn sandbox policy surface) and **`state/goal.rs:42`** (goals). `speaks_pinned_protocol(..)` → `protocol_capabilities(..)` → `observed_capabilities(..)` is read at **`service/child_transcript.rs:136`** (child transcripts), **`registry/record/browser_mcp.rs:8`** (browser tools notice) and **`sage-acp-store/src/store/history_sessions.rs:115`** (permission requests). The identity those last three parse (`codex-app-server-observed-<ver>`, `degrade.rs:65-68`) is **persisted in SQLite** capability snapshots, so stored sessions carry it forward. Fixing 3 sites would still leave a `0.175.0` user without browser tools, child transcripts, goals, or a native turn policy. | **Blocking** |
| C6 | §2.2 G3: `CODEX_ASK_NATIVE_APPROVAL_PROVEN` at `access_policy.rs:3,219` | It is also read in **`sage-acp-store/src/store/history_sessions.rs:118`** (`permission_requests_supported`) and re-exported at `sage-acp-core/src/lib.rs:60`. WS-1's file list omits the store. | Medium |
| C7 | WS-1 gate: Codex `0.175.0` must receive `NewerThanTested` | Internal contradiction: §3.1 sets `tested_baseline = 0.175.0`, which makes `0.175.0` **`Characterised`**. Also, no `0.175.0` wire evidence is committed. The pinned schema digest and contract are for `0.167.0` (`codex_protocol.rs:20-33`). Calling `0.175.0` "tested" claims a CI contract that does not exist. | Medium |
| C8 | §2.2 G4: strict `ok_or(Malformed)` on ignored notifications tears down the session | **Confirmed**, and worse than stated. `Malformed → AdapterRuntimeError::Frame` (`runtime/support.rs:268-272`) → `fail_deferred_frame` sets `teardown = true` (`adapter_pump/ingress/teardown.rs:145-159`). The codex binding has **115** `IngressError::Malformed` sites. But **unknown methods are already Tier B**: `other => record_unprojected(..); IgnoredLate` (`incoming/notifications.rs:328-331`). The real Tier-B scope is *known-but-ignored* methods with strict required fields (e.g. `:56-58`, `:94-106`). | Confirmed (scope narrower) |
| C9 | §3.3 Tier C / WS-2: `deny_unknown_fields` on inbound wire is a live hazard; add a `check-policy.mjs` lint | No inbound **upstream** wire struct in `crates/sage-binding-*` uses `deny_unknown_fields`. The 6 binding hits are Sage-owned schemas: the Codex curated `manifest.rs`, Sage's own `CodexDiscoveryModel` output DTO (`discovery/types.rs:55`), and Sage's own Pi extension bridge (`bridge_ready.rs:9-24`, `bridge/files.rs`, `support/artifacts.rs`). Upstream frames are decoded by manual `serde_json::Value` walks, which a serde-attribute lint cannot see. The lint has **near-zero ROI** and cannot be written reliably ("is this struct inbound wire?" is not lexically decidable). | Medium |
| C10 | §3.3: `intent/tool_execution.rs:9` "already documents this exact insight" for upstream wire | That comment is on `SpillRef`, a **Sage-internal SQLite DTO** ("compatible with v38 rows"), not on harness wire. The citation is out of context. | Low |
| C11 | §3.2: Claude `sdk/bridge/inbound.rs` returns `BridgeError::Frame` on unknown `stream_event`/`system` subtypes | Unknown control subtypes get a polite error reply (`inbound.rs:168-174`), and unknown top-level branches fall through `_ => {}` (`:224-227`, `:274`). The 7 `BridgeError::Frame` sites are correlation and state invariants (`:62,:119,:125,:130,:135,:160`). The one real additive-drift risk is `available_commands(reply).map_err(|_| BridgeError::Frame)` on `initialize` (`:109`). | Medium |
| C12 | §3.2: Antigravity should "map unknown `toolCall` kinds to `ToolCategory::Other`" | Already implemented: `ToolCategory::from_wire` maps unknown kinds to `Other` (`sage-acp-protocol/src/intent/tool_category.rs:24`, round-trip test at `:111`). | Low |
| C13 | §3.2: Pi "unknown extension UI methods … poison `self.poisoned = true`" | `poisoned` is set only on mandatory-deny egress failure (`runtime.rs:362`, a security teardown), staged-initialize failures (`runtime/ingress.rs:111,129`) and bridge-ready failures (`support/bridge_ready.rs:41,129`). No unknown-UI-method path sets it. Unsubstantiated. | Low |
| C14 | §2.2 G11 / §3.4: a "50+ method" trait; the proposed core of "~14 methods" plus 6 sub-traits covers it | **73 methods** (`adapter/model.rs:115-455`), of which only **6 are required** (`capabilities`, `command`, `ingest`, `unfinished_replies`, `held_batch`, `commit_mandatory_egress`). The other 67 have defaults. The §3.4 decomposition **omits 22 methods** (`command_catalog_path`, `validate_ingress`, `title_started`, `title_completed`, `title_requires_teardown`, `mcp_revision`, `finish_model_config_hydration`, `provisional_turn_pending`, `defer_cancel`, `next_request_deadline`, `poll_request_deadlines`, `goal_pending`, `native_rpc_pending`, `child_read_pending`, `frames_repeat_terminal`, `downgrade_reply`, `take_native_rpc_reply`, `abandon_passive_read`, `cancel_permission`, `frame_rejection_note`, `discard_invalid_response`, `harness_turn_mode`). A composition seam **already exists**: `NativeRuntime<T: TitleLane, C: CatalogLane>` (`runtime.rs:35,83`; `runtime/state.rs:46,55`). There are 10 `impl HarnessAdapter`, including the all-forwarding `InterceptingAdapter`, and ~260 `HarnessAdapter` references in `sage-acp-runtime`. | Medium (ROI) |
| C15 | §4.1: the permission gate is `redaction/command.rs:33-37`; fix it there | There are **two** gates. The **first** is `redaction/text.rs:136-147` (`redact_with`). In `Mode::Permission` it rejects the whole command if **any** shell token is an absolute path, *and* if `shell_tokens` fails (unbalanced quotes), **before** `command::redact` runs. Relaxing only `command.rs:33-37` is a **no-op**. **[probe]** `cd C:\Users\alice\repo && git status`, `cd /home/alice/repo && cargo test`, `rm -rf /tmp/build`, `type D:\work\client\notes.txt`, and `echo 'unbalanced` all return `Err(Hidden)`; `cat ~/notes.txt` is already shown. | **Blocking** |
| C16 | §4.1: change the signature to `sanitize_command_summary_with_mapper` | `sanitize_command_summary` has **12 production callers in 4 binding crates**: Claude `runtime_translate_permission_text.rs:26`, `_permissions.rs:124`, `_subagents.rs:179,183`, `_turn.rs:71,77`; ACP `translator/permission_text.rs:92`, `translator/tool_input.rs:121`; Pi **`bridge/files.rs:101`** (maps *any* error to `Refusal::Undisplayable`, so the Pi edit is **refused**) and `runtime/support/tool_output.rs:190`. Most call `.ok()`, so `Hidden` also **silently blanks commands on tool rows**, not just approval cards. Claude's `displayable_command(command)` takes no mapper. `ResourceMapper::map_existing` (`adapter.rs:74-97`) **touches the filesystem** and is unsuitable per shell token on the ingest path. | **Blocking** |
| C17 | §4.2: `detect_absolute_path` treats URL path segments as POSIX paths, so Pi errors become `See: [path] [path]` | **Falsified [probe].** `paths.rs:230` already excludes `://` (`previous == ':' && starts_with("//")`). Twenty URL shapes were preserved verbatim in **all four** modes (diagnostic, reply, prose-hiding-paths, command-output): GitHub blob/tree URLs, `#fragments`, `localhost:11434`, `127.0.0.1:8080`, `@scope` npm URLs, quoted, parenthesised, `<…>`, Markdown links, `See:https://…`. A regression test already locks this in (`regression_tests.rs:713-714`). The **only** `[path]` reproduction found is a real local path: `See: ~/.pi/agent/auth.json /Users/alice/.pi/agent/models.json` → `See: ~/.pi/agent/auth.json [path]`. The Akaza string most likely named Pi's own installed docs/config **files**, which the render contract (`docs/harness-render-contract.md:76`) correctly hides. The "fix" as specified would change nothing. | **Blocking** |
| C18 | §4.2: preserve "scheme, host, port and URL path verbatim"; redact only secret query values | **[probe]** exposes two real defects the spec missed. (a) **Over-redaction:** any sensitive query key redacts the *entire* URL (`docs: https://docs.x.ai/…?api_key=sk-…` → `docs: [redacted]`; `see https://example.com/a?redirect=/home/x` → `see [redacted]`; `url=https://example.com/path` → `[redacted]`). (b) **Existing secret leak:** path-embedded credentials pass through untouched: `https://hooks.slack.com/services/T…/B…/<secret>` and `https://api.telegram.org/bot<id>:<token>/getMe` are printed verbatim by `sanitize_diagnostic_text`. A rule of "preserve the URL path verbatim" would enshrine (b). | **Blocking** (security) |
| C19 | §4.3: stdout EOF racing in latches `TreeExit::ProtocolFailure` (`observed_bytes: 0`) | Stdout EOF maps to **`TreeExit::Exited { code: None }`**, not `ProtocolFailure` (`process_driver/types.rs:257-266`), and in the `Reusable` state an EOF is **tolerated** with a deadline (`live_runner/drive.rs:286-293`). `ProtocolFailure` comes from `failed()` (`live_runner.rs:307-328`). In the idle states that happens when (a) an **idle stdout frame is rejected by the adapter** (`drive.rs:259-266`, WARN `live_runner.drive.reusable_stdout`), (b) the retained/Prepared state sees an unexpected mailbox message (`drive.rs:336-347`, WARN `live_runner.drive.retained`), or (c) the fall-through arm fires (`drive.rs:305-308`, e.g. `ReaderTerminal::Io`). `observed_bytes` is a **stderr-summary** field in the WARN, not a property of the exit. | **Blocking** |
| C20 | §4.3: idle parking closes stdin and races the shutdown | The park path (`idle_release.rs:246` → `live_lanes.rs:137` → `codex_live/live_cancel.rs:69-116` → `host.shutdown(deadline)`) only **enqueues** `WorkerCommand::Shutdown`. Stdin is closed in `finish()` **after** `exit.reason` is fixed (`live_runner/shutdown.rs:41,65-75`). When the Shutdown is dequeued first, `requested_shutdown` yields `TreeExit::Cancelled` (`live_runner.rs:350-371`) → `Intentional`. So the spurious path needs a process-tail or idle-frame event to be dequeued **before** the Shutdown: a harness that exits or emits a late frame on its own while idle. One plausible chain links to C8: a late idle notification rejected as `Malformed` hits (a) above. | **Blocking** |
| C21 | §4.3 rule 4: treat EOF/exit as `Cancelled → Intentional → Park` whenever `already_closed \|\| durable_completed \|\| durable_cancelled` | `Park` requires **`durable_completed && Intentional`** (`observability.rs:38`). `durable_cancelled` with `Intentional` gives `Retain`. The rule also **reverses an existing invariant test**, `an_unsolicited_exit_after_a_completed_turn_recovers_instead_of_parking` (`observability.rs:131-142`), which the spec never mentions. | High |
| C22 | §4.4: truncation "slices raw markdown prompt tokens" (example: ``Fix `crates/sage-acp-core``) | `prompt_title` is **word-granular** (`prompt.rs:76-106`). A non-first word is kept whole or dropped, never cut. Only an over-long **first** word is cut on grapheme boundaries (`:92-103`). The spec's example output cannot occur. **[probe]** The real defects: `Explain "why does the idle park warn" in logs` → `Chat: Explain "why does the idle park` (unbalanced quote at a word boundary), and an over-long first token cut mid-identifier (`prompt.rs-and`). Balanced spans are already fine: `Run \`cargo test -p sage-acp-core --lib\`` stays intact, and stripping its backticks would make a good title worse. | Medium |
| C23 | §2.2 G9 / §4.5: per-chat access mode is ephemeral client state; persist `desired_access_mode` on "the durable chat record" | Durable per-session access **already exists** in SQLite. `chat_access_choices` and `chat_access_confirmations` (`sage-workbench-store/src/settings_store/chat_access.rs:16-34`) hold the chosen mode; `carry_chat_access` walks the `preceding_session` chain (`src-tauri/src/commands/acp/session_access.rs:100-134`). **Permissive modes require a native confirmation token**: `prepareChatAccess` → `grantChatAccess` (`src/features/chat/state/sessionAccessActions.ts:115-123`; `session_access/chat.rs:235-286`). The TS draft is applied durably straight after `startSession`, before `activateSession` (`acpActionController.ts:304-319`). A failed activation does **not** by itself lose a successfully applied draft. The real gap is narrower: **no chat-keyed row exists before the first session**, and there are competing root causes (C24). | **Blocking** |
| C24 | §4.5 root cause of the Pi Read-only reversion | Unproven. A Rust-side **silent** fallback fits the symptom just as well. `turn_access_mode` → `turn_mode_for_binding` → `starting_access_modes(.., characterised, ..)` → for `pi-rpc`, `admitted_modes` collapses to `PI_READ_ONLY` whenever `bridge::install::installed(version)` errs or the build is not `runs_tested_features()` (`registry/access.rs:34-48`; `access_policy.rs:162-183`). `turn_among` then quietly returns the fallback instead of the chat's choice (`access_policy.rs:247-258`). Persisting the choice in yet another table would not fix that path. | **Blocking** |
| C25 | §5.1: `sage-ui-model` may depend on `sage-acp-store` / `sage-workbench-store` "types only, NO `store-sql`", yet must have "ZERO `rusqlite`"; CI will prove it | Both store crates take **`rusqlite` and `sage-db/store-sql` unconditionally** (their `Cargo.toml` `[dependencies]`). No "types-only" mode exists, so any dependency on them pulls SQLite in transitively. `cargo-layering-policy.mjs` only checks **direct, non-optional** `rusqlite` for `NO_DIRECT_SQL_CRATES` (`sage`, `sage-acp-runtime`, `sage-acp-service`; `:9-13,251-259`), and a new crate is not in that set. Only the Tauri/wry/tao wall is transitive (`:152-197`). | **Blocking** |
| C26 | §5.1 + §5.4 #2: `sage-ui-model` may depend on `sage-acp-service`, and `sage-acp-service` "emits the updated `ChatViewModel`" | That is a **dependency cycle**. Also, `sage-acp-service` pulls in all four bindings, the runtime, the browser, and tokio, and `sage-acp-core` itself pulls tokio, regex, url, and `windows`. So "compiles and runs in milliseconds / no Tokio" (§5.1, §7) is false for any graph that includes them. | **Blocking** |
| C27 | §5.3: `project_chat_view_model(&ChatPageProjection, ..)`; `turns: Vec<TurnViewModel>` | No `ChatPageProjection` exists. The page type is `AcpChatPage` (`sage-acp-store/src/projection.rs:398-438`), with `turns: BoundedVec<TurnProjection, 20>`, `items: BoundedVec<ItemProjection, 256>`, `activities: BoundedVec<_, 32>`, `browser_operations: BoundedVec<_, 32>`, and a `next_cursor`. Using a bare `Vec` throws away the type-level bounds that `AGENTS.md` requires. | High |
| C28 | §5.4 Step A: a new `chat_view_model_delta` channel | Append-only projection deltas **already exist** (`sage-acp-store/src/store/projection_delta.rs`, PR 9 / `b9e6a7ba8`), and so do the `projection_revision` and `child_projection_epoch` invalidation rules (`projection.rs:415,429-433`). The spec defines neither how its deltas relate to these nor their ordering and coalescing semantics. | High |
| C29 | §2.2 G6 / §3.2 Pi: Pi error URLs pass through `diagnostic.rs` | The Pi error text goes through `failure_text` → `sanitize_diagnostic_text` (`sage-binding-pi/src/translator/events/turn.rs:253-277`). Structured text goes through `reply_text` (`decode.rs:155-157`), and another reason path goes through `display_text` (`turn.rs:309`). No URL-mangling path was found in any of them (C17). | Medium |
| C30 | §6: "every workstream has **disjoint file ownership**" | False. The WS-2 trait split touches every `impl HarnessAdapter` (all four bindings) and runtime callers, which overlaps WS-1 (`sage-binding-codex`), WS-3 (binding permission-text callers and `sage-acp-runtime/src/process_driver/`), and WS-4 (`sage-acp-service`). WS-1 (`registry/access.rs`) and WS-4 (`sage-acp-service` `send_chat_turn`) share a crate and an access path. `AGENTS.md`: "one active production-code writer per checkout". | High |
| C31 | §1 table, row 2: the Pi access defect is a "runtime lifecycle" (Rust) bug, but its cited cause is `chatAccessDrafts.ts` | The classification and the cited cause disagree. Per C23/C24 the real cause is unknown, so the 3/3/6 split that §1 and the companion ADR §11.2 build on is not established. | Medium |

**Confirmed accurate:** the line ranges for `codex_compatibility.rs:41-50`, `characterisation.rs:22-30`, `registry/access.rs:43-46`, `degrade.rs:79-88`, `access_policy.rs:3,219`, `notifications.rs:56-107`, `command.rs:33-37`, `command_summary.rs:46-57` (`:56`), `reader.rs:36-40,60`, `observability.rs:9-19`, `idle_release.rs:246`, `chatAccessDrafts.ts:47-58`, `acpActionController.ts:304-319`, `acpTurnState.ts:236-243` (G10 is real: only `toolState === "inProgress"` suppresses the fallback, while `ToolState` also has `Pending` and `WaitingForApproval`, `lifecycle.rs:217-225`), and `TurnEditSummary.tsx:315`. Also confirmed: the weekly cron `41 5 * * 1` in `harness-protocol.yml`, no ACP-harness `*.contract.mjs` under `scripts/harness-wire/`, `HomePrefix::shorten` exists (`redaction/home.rs:144`) and is **already used in prose redaction** (`prose.rs:42`), and the layer table in `cargo-layering-policy.mjs:22-47`.

### 8.3 Architectural & Risk Critique

#### Blocking

1. **WS-1 needs a floor, not a renamed ceiling.** For every harness that degrades, `runs_tested_features()` reduces to "is the version at or above a floor?" (`Characterised` and `NewerThanTested` both return `true`). Add `characterise_floor(reported, min, tested)` to `release_version.rs`:
   - `< min` or unreadable → `Uncharacterised`;
   - `min ≤ v ≤ tested` (non-prerelease) → `Characterised`;
   - `> tested` → `NewerThanTested`;
   - prereleases of `min` → `Uncharacterised`.

   Set Codex `min = 0.167.0` and `tested = 0.170.0`, the newest build with committed evidence, until a `0.175.x` contract is captured. Route **all 8** call sites in C5 through one exported `codex_build_policy(version) -> CodexCapabilities`. Do that by replacing the body of `observed_capabilities` (so all 8 call sites keep compiling) rather than editing 5 crates by hand. Keep `codex_proven_builds.json` for CI evidence only. Rewrite `characterisation.rs:58-96` (`unproven_codex_releases_do_not_inherit_tested_features`) on purpose, and state that the `codex_compatibility.rs:1-2` policy ("release ordering never grants protocol capabilities") is being **reversed by owner decision**. Leave the managed/curated packet identity (`PINNED_PROTOCOL_IDENTITY`) unchanged.
2. **Codex access modes on unknown builds are a security surface, not just a feature flag.** `WorkspaceWrite`/`FullAccess` depend on sandbox/approval wire strings (`turn_policy.rs:49-60+`). The existing post-hoc guard, `IngressError::TurnAccessRefused` ("Codex took the pending prompt into a Turn running under other access", `incoming.rs:248-249` → `HarnessTurnRefused`), is what makes "trust newer builds" defensible. WS-1 must name it as the safety net and add a `NewerThanTested` regression test proving a mismatched turn access is still refused.
3. **WS-3 permission redaction must change the gate that actually fires** (`text.rs:136-147`, C15). It must define the policy for **non-workspace, non-home** absolute paths (`/tmp`, `D:\…`, UNC). The spec is silent. The choices are `[path]` (the user approves `rm -rf [path]` blind) or keeping `Hidden` for exactly those tokens. That is an owner call and must be written down. Also amend `docs/harness-render-contract.md:76` explicitly if `~/…` is admitted into persisted permission payloads. The prose precedent (`prose.rs:42`) makes `~` acceptable, but the contract text must say so. Use a **lexical** workspace-root prefix strip, not `map_existing` (C16), and thread it through all 12 callers, including Pi `bridge/files.rs:101`, whose refusal semantics change.
4. **WS-3 diagnostic redaction must be re-diagnosed before any code.** Capture the raw Akaza Pi error text (Pi session JSONL or the stored item) and add it as a failing corpus case. If it names local files, the right fix is **home-shortening in `PathMode::Diagnostic`** (as prose already does), not URL parsing. Separately, fix the two real defects from C18: redact only the sensitive query value, not the whole URL; and **add path-embedded credential detectors** (Slack/Discord webhooks, Telegram `/bot<id>:<token>/`) with canaries in `corpus_data.rs`.
5. **WS-3 idle park must be reproduced from logs, then fixed in the state machine.** First record which checkpoint fires on Akaza (`live_runner.drive.reusable_stdout`, `live_runner.drive.retained`, or a `ProcessExit` in `Reusable`) and the matching `protocol_failure_reason`. Then:
   - (a) if it is a late idle frame rejected by the adapter, the fix is Tier-B tolerance in that binding (C8);
   - (b) if it is a process-tail message beating the Shutdown, make the **shutdown request visible to `drive` before it is dequeued**: a `shutdown_requested` latch on the `DriverMailbox`, or a priority lane for `Worker` envelopes, which `failed()`/`failed_with_exit()` consult when a durable completed cursor exists.

   An `Arc<AtomicBool>` read only by `reader.rs` threads changes **log levels, not dispositions**. Downgrading `reader.rs:36,60` to `debug!` unconditionally is the right cosmetic fix on its own, because `finish()` already logs the classified outcome. Keep `an_unsolicited_exit_after_a_completed_turn_recovers_instead_of_parking` green for exits with no shutdown in flight.
6. **WS-4 crate graph.** Put `sage-ui-model` at **L4**. It may depend on `sage-core`, `sage-domain`, `sage-acp-protocol`, `sage-acp-core` (optional, to be minimised), and `sage-acp-store` (projection types), and **never** on `sage-acp-service` or `sage-acp-runtime`. Service or shell calls the view model, never the reverse. Either (a) accept transitive `rusqlite` honestly, add `sage-ui-model` to `NO_DIRECT_SQL_CRATES`, and forbid `rusqlite::Connection` in its public API; or (b) first extract `AcpChatPage`/`TurnProjection`/`ItemProjection` into a SQL-free L1/L2 `sage-acp-projection` crate. Drop the "milliseconds / no tokio" claims unless (b) is done. Update `docs/architecture.md` §7 too, because `cargo-layering-policy.mjs:219` names it as the source table.
7. **WS-4 access durability must extend what exists, not invent a parallel store.** Add a **chat-keyed** pre-session choice to `chat_access_choices` (or a sibling table) that `carry_chat_access` seeds into the first session. Make `turn_among`'s fallback **loud**: a typed `AccessDowngrade { chosen, applied, reason }` surfaced to the composer instead of a silent Read-only. Preserve the **native confirmation-token gate** for permissive modes. The §5.3 `ChatIntent::SendPrompt { access_mode }` / `SetAccessMode` would bypass it, which is a security regression. The atomic `send_chat_turn` must also carry what the TS flow relies on today: `clientIntentId` (idempotency), `expectedProjectionRevision`, `projectGeneration` (staleness), and `replaceHead`.
8. **The `ChatViewModel` contract is not ready.**
   - §5.2 lists 13 block kinds and §5.3 lists 12, and the two sets differ (`UserInputCard`, `ApprovalCard`, and `ThoughtSummary` appear in one but not the other).
   - It omits surfaces the page already carries: `browser_operations` and `browser_operations_collapsed`, the nested activities (`ActivityProjection.depth`, child transcripts read separately via `child_projection_epoch`), `session_activities`, `session_notices`, `goal`, `usage`, `session_config` / `restored_session_config`, `imported_history`, agent images, artifacts, and edit dispositions.
   - It needs a **per-turn memoised projection keyed by `(turn_id, TurnProjection.revision)`** so a streaming token re-projects one turn, not the page, plus a written mapping onto the existing `projection_delta` protocol (C28).
   - Without these, Step A becomes a second, partial projection living next to the TS one, which is the "dual-ownership limbo" §7 itself forbids.

#### Non-blocking (fix in the revision or track)

9. **Cut WS-2 down.** Drop the `HarnessAdapter` split from Phase 1. It is high-churn and low-ROI (C14). If grouping is wanted, add doc-section grouping inside `model.rs` and extend the existing `TitleLane`/`CatalogLane` pattern. Drop the `deny_unknown_fields` lint (C9). Keep and **sharpen** the Tier-B work: triage the 115 Codex `Malformed` sites into "identity/correlation/security" (stay fail-closed) and "ignored-notification shape" (degrade to `IgnoredLate` + `record_unprojected`), and make Claude `initialize` command-list drift degrade (C11). Wire-drift fuzzing belongs in `sage-binding-*` tests, keyed off `scripts/harness-wire` contracts.
10. **Ship the one-line G10 fix now.** Gating it behind the WS-4 crate holds a user-visible bug hostage to a refactor. Fix `acpTurnState.ts:241` to treat `pending`/`waitingForApproval` as non-terminal now, with a test, and port the rule into Rust later. Treat the WS-5 CSS/ARIA items the same way. Only `TurnEditSummary.tsx` / `edited-files-card.css` have paths; the other three (light bubble token in `src/styles/global.css:211`, `SettingsResourcesPage.tsx`, the ARIA owners) must be named before any disjointness claim.
11. **Titles (G8).** Trim a trailing unbalanced opener (`"`, `'`, `` ` ``, `(`, `[`, `{`) together with its fragment. Prefer dropping a first token that would be grapheme-cut mid-identifier when a later word fits. **Do not** strip balanced backticks.
12. **Cross-OS P0 versus Akaza-only gates.** The metadata claims Windows/macOS/Linux P0, yet every gate in WS-1..WS-6 is Akaza (Windows). Require the existing CI matrix to be green for touched crates (`ci.yml` Rust on `ubuntu-latest`; `main.yml` on `windows-latest` + `macos-latest`).
13. **Evidence hygiene.** Commit the raw Akaza capture (process list, Private bytes per PID, the startup marks, the WARN lines for G5/G7, the Pi error string, the Codex version line) under `docs/performance/` before quoting it as a baseline. Every "Exact Root Cause Verified" cell in §1 should cite a log line or a probe, and four of them do not hold up (C17, C19/C20, C22, C23/C24).
14. **ACP contract capture in CI.** `agy acp` needs an installed binary and likely auth in CI. State the install and auth path, or limit the daily job to OpenCode and Custom ACP until it exists.

### 8.4 Exact Adjustments Required Before Execution

1. **§3.1:** replace the table and struct with the floor-based `characterise_floor` described in 8.3 #1. Codex `min 0.167.0` / `tested 0.170.0`. Delete the invented Antigravity/Pi/OpenCode floors or set them to their current tested values with a note. Delete the "refuse launch" rows for degrading harnesses. State Claude's same-minor-line algorithm and whether it is unified.
2. **§2.2 G1–G3 and WS-1 files:** add `sage-binding-codex/src/turn_policy.rs`, `state/goal.rs`, `admission/record.rs`; `sage-acp-service/src/service/child_transcript.rs`, `registry/record/browser_mcp.rs`; `sage-acp-store/src/store/history_sessions.rs`; and the `codex_compatibility` test modules. Add the persisted-identity note. Fix the `0.175.0 → NewerThanTested` gate so it matches the chosen baseline. Add the `TurnAccessRefused` regression test.
3. **§4.1 / WS-3:** retarget the fix to `redaction/text.rs:136-147` plus `command.rs:33-37`. List all 12 callers. Specify the non-home path policy (owner decision) and the lexical root stripping. Amend `docs/harness-render-contract.md:76`. Correct the §7 corpus example to current-behaviour-aware expectations (today: `curl -H [redacted] [redacted]`).
4. **§4.2 / WS-3:** replace the URL root cause with "unreproduced; capture the Akaza string first". Add the C18 query-value and path-secret fixes as explicit deliverables with canaries.
5. **§4.3 / WS-3:** replace the root cause and rules 1–5 with the C19–C21 analysis and the 8.3 #5 plan: a log-driven reproduction test in `process_driver`, then a mailbox-level shutdown latch or priority. Make the `reader.rs` log downgrade unconditional.
6. **§4.4:** replace the mechanism description and the example (C22). Drop the backtick stripping.
7. **§4.5 / WS-4:** rewrite on top of `chat_access_choices`/`carry_chat_access` and the confirmation-token flow. Add the loud `AccessDowngrade`. Require a reproduction that separates C23 from C24 before choosing a fix.
8. **§5.1:** L4 placement, no `sage-acp-service` edge, the honest `rusqlite` stance (or the projection-crate extraction), the `NO_DIRECT_SQL_CRATES` entry, and the `docs/architecture.md` §7 update.
9. **§5.2–§5.4:** one reconciled `TurnBlock` set covering the C27 and 8.3 #8 surfaces, `BoundedVec` everywhere, per-turn memoisation, the delta mapping onto `projection_delta`, and a `ChatIntent` that carries the idempotency/staleness fields and keeps the confirmation-token gate.
10. **§6:** redraw the dependency graph to WS-1 ∥ WS-3 (redaction, titles) ∥ WS-2-lite. WS-3 idle park only after reproduction. WS-4 after the §5 revision. Either assign separate worktrees per stream or drop the "disjoint" claim. Move the G10 one-liner and the CSS/ARIA fixes to an immediate polish ticket.
11. **§1:** re-label the "Exact Root Cause Verified" column as "Hypothesis (unverified)" for G6/G7/G8/G9 until 8.4 #4–#7 land, and fix the row-2 classification (C31).

### 8.5 Answers to the Commissioning Questions

- **Missed Codex gates?** Yes, 5 more call sites, and one of them is in the **store** crate (C5, C6). `protocol_capabilities` is reached through `speaks_pinned_protocol` in 3 places. `PINNED_CODEX_VERSION` is also the *default* `runtime_version` (`state/construction.rs:14,61`) and the `None` branch in `turn_policy.rs:32` and `goal.rs:47-51`. The managed-packet path stays pinned on purpose.
- **Off-by-one?** Yes (C1). `min_supported ≤ v < tested_baseline` is `Uncharacterised` under `characterise_against`, so the table's `Characterised` row is unimplementable. Applied literally, it demotes `0.167.0`/`0.167.1`/`0.170.0`.
- **Brittle wire decoders / `deny_unknown_fields`?** Brittleness is real but narrow: Codex known-but-ignored notifications (C8) and Claude `initialize` (C11). `deny_unknown_fields` affects **no** inbound upstream wire today (C9). The `HarnessAdapter` split is busywork for Phase 1 (C14).
- **Home-shortening and URL preservation versus privacy invariants?** `~/` is not an absolute native path and has a prose precedent. It is acceptable if the contract text is amended. Keeping the URL *path* verbatim is **not** safe as a rule (C18b). The redaction callers mostly have **no** mapper in hand (C16).
- **Exact idle-park race?** Not the one in the spec. See C19–C21: an atomic in the reader threads is neither sufficient nor aimed at the decision point.
- **Title truncation mechanism?** Word-granular, with a grapheme cut only for an over-long first word (C22).
- **Where does access mode live today?** In `sage-workbench-store` `settings_store`: `new_chat_access` (per-harness default for new chats) plus `chat_access_choices` / `chat_access_confirmations` (per **session**). Nothing lives in `sage-acp-store`. A chat-keyed pre-session row needs a small additive `CREATE TABLE IF NOT EXISTS`-style change in `settings_store/chat_access.rs` (that module migrates with idempotent DDL, not numbered migrations), not an `sage-acp-store` schema bump.
- **L4 or L5 for `sage-ui-model`?** L4, with no service edge (C25, C26).
- **Do `ChatViewModel` and `TurnBlock` cover reality?** Not yet (C27, C28, 8.3 #8).
- **Are WS-1..WS-6 disjoint?** No (C30).
- **Companion ADR §11?** Directionally consistent with this spec. Its factual corrections were applied in that file (see its §11.5), notably: the 3/3/6 defect split rests on unverified root causes, the GPUI idle kill criterion was compared against a **5-chat active** baseline, and the CEF OSR "clean compositing" claim is one-sided.

### 8.6 Sign-Off

| Item | Status |
|---|---|
| Strategic direction (backend-first, view model, no forced ACP) | **Agree** |
| WS-1 (as corrected by 8.4 #1–#2) | **GTG after edit**: small, mechanical, high-value |
| WS-2 | **REVISE**: cut down per 8.3 #9 |
| WS-3 titles + `reader.rs` log levels | **GTG after edit** |
| WS-3 permission and diagnostic redaction | **REVISE**: wrong gate, unreproduced root cause, path-secret leak (C15–C18) |
| WS-3 idle park | **REVISE**: reproduce first (C19–C21) |
| WS-4 / WS-5 | **REVISE**: crate graph, access-mode design, `ChatViewModel` contract (C23–C28) |
| WS-6 | **REVISE**: add cross-OS CI and committed evidence (8.3 #12–#13) |

*Reviewer: Claude Opus 5.5 (High). Audit performed against `b9e6a7ba8` on 2026-12-10. No production or test code was modified; the empirical probe lives outside the checkout.*

---

## 9. Pass 2 GTG Verification — Rev 2 (Claude Opus 5.5 High)

> [!IMPORTANT]
> **VERDICT: GTG.** Revision 2 resolves all 11 required adjustments in §8.4 (#1–#11), checked against the code at `b9e6a7ba8`. Pass 2 found nine leftover defects. All were bounded and had one clear fix, and none changes the architecture, the owner decisions, or the §6 sequencing, so they were corrected in place (§9.3) rather than sent back for a Rev 3. Execution may start in §6 order: WS-0 now, WS-1 ∥ WS-2-lite ∥ WS-3 (redaction, titles), the WS-3 idle-park fix only after reproduction, then WS-4 → WS-5 → WS-6.

### 9.1 Method

- Re-read §§1–7 in full and checked every cited path, line range, symbol, constant, and count with `git grep` and direct reads at HEAD `b9e6a7ba8`. That covered `release_version.rs`, `codex_compatibility.rs`, all `observed_capabilities` / `speaks_pinned_protocol` call sites, `incoming.rs`, `access_policy.rs`, `history_sessions.rs`, `sdk/admission.rs`, `antigravity.rs`, Pi `native_admission.rs`, `redaction/{text,command,home,prose,corpus}.rs`, `command_summary.rs`, every `sanitize_command_summary` caller, `reader.rs`, `observability.rs`, `prompt.rs`, `chat_access.rs`, `session_access.rs`, `session_access/chat.rs`, `chatAccessDrafts.ts`, `sessionAccessActions.ts`, `projection.rs`, `projection_delta.rs`, `acpProjectionDelta.ts`, `session_event.rs`, `cargo-layering-policy.mjs`, `docs/architecture.md`, `docs/harness-render-contract.md`, and `.github/workflows/{ci,main,rust,desktop-packages,harness-protocol}.yml`.
- No production or test code was changed. Only this spec and the companion ADR's Status line and §11 were edited.

### 9.2 Checklist: §8.4 Items #1–#11

| # | §8.4 requirement | Rev 2 location | Result at `b9e6a7ba8` |
|---:|---|---|---|
| 1 | Floor-based `characterise_floor`; Codex `min 0.167.0` / `tested 0.170.0`; no invented floors; no new refusals; state Claude's rule | §3.1 | **Resolved, with 2 fixes.** The algorithm matches §8.3 #1, and Claude's same-minor-line rule (`admission.rs:90-104`) is kept, not unified. **Fix A:** `ReleaseVersion::same_core` **does not exist** (only `parse`, `is_prerelease`, `same_minor_line`), so the sketch would not compile. The clause is also redundant: `Ord` (`release_version.rs:92-103`) already puts `0.167.0-rc.1 < 0.167.0`, so `found < floor` alone covers prereleases of `min`. It was removed. `found <= ceiling && !found.is_prerelease()` handles `0.168.0-alpha.1` correctly: it is `>= floor`, `<= ceiling` and a prerelease, so it lands in `NewerThanTested`. That keeps today's `characterise_against` precedent (`0.170.0-alpha.3` → `NewerThanTested`, `release_version.rs:196`), and `runs_tested_features()` is `true` for both states (`sage-domain/src/harness.rs:107-109`), so it grants nothing extra. Boundary tests were added. **Fix B:** the Antigravity and Pi "`< min`" cells said "Degrades", but both **refuse at admission** today: Antigravity when unreadable or `< 1.5.1` (`antigravity.rs:19,164-172`), Pi when unreadable or `< 1.5.0` (`native_admission.rs:62-73`). The cells were corrected. Behaviour is unchanged, because with `min == tested`, `characterise_floor` is exactly `characterise_against`. |
| 2 | All gating sites, persisted identity, `0.175.0 → NewerThanTested`, `TurnAccessRefused` test, store in WS-1 | §2.2 G1–G3, §3.1, §3.2, WS-1 | **Resolved, with 1 fix.** All **8** sites were confirmed: `characterisation.rs:23`, `registry/access.rs:45`, `degrade.rs:81`, `turn_policy.rs:27`, `state/goal.rs:42` call `observed_capabilities`; `child_transcript.rs:136`, `browser_mcp.rs:8`, `history_sessions.rs:115` call `speaks_pinned_protocol` → `protocol_capabilities` → `observed_capabilities`. "5 crates" counts `sage-acp-protocol` (owner of the function) plus core, binding-codex, service and store; `turn_policy.rs:137` is test-only. `CODEX_ASK_NATIVE_APPROVAL_PROVEN` is read at `access_policy.rs:3,219`, re-exported at `lib.rs:60` and read at `history_sessions.rs:118`. `TurnAccessRefused` is declared at `incoming.rs:248-249` and raised at `state/turns.rs:147`. **Fix C (layering):** `codex_build_policy` sits in `sage-acp-protocol` (L1, depends only on `sage-core`) and cannot use `sage_acp_core::ReleaseVersion` (L2) without an upward edge that `cargo-layering-policy.mjs` rejects. The spec now moves the dependency-free `ReleaseVersion` down to L1 with a `sage-acp-core` re-export, and requires `codex_characterisation` to switch to `characterise_floor`. Without that switch, full-capability `0.175.0` would still report `Characterised`. |
| 3 | Both gates, all callers, non-home policy, lexical stripping, render-contract amendment, honest §7 corpus example | §4.1, WS-3, §7 | **Resolved, with 3 fixes.** Both gates were confirmed (`text.rs:136-147` rejects before `command.rs:33-37`). `HomePrefix::shorten` is at `home.rs:144`, is already used by prose (`prose.rs:42`), and does no disk I/O on the ingest path (siblings are pre-read at startup). The fail-closed `Hidden` policy for non-workspace, non-home paths is written down, and `harness-render-contract.md:76` is the right line to amend. **Fix D (exact count):** there are **10 production callers in 3 binding crates** (Claude 6, ACP 2, Pi 2), not "12 in 4". The only other call is the `cfg(test)` corpus harness (`corpus.rs:263`), and `sage-binding-codex` uses its own `bounded_command_summary`. The "12 / 4" figure came from the Rev 1 audit (C16). It is corrected throughout. **Fix E (security):** lexical stripping now collapses `.`/`..`, compares Windows prefixes case-insensitively, and requires the path to stay strictly under the root. Before this, `cd C:\repo\..\..\Users\alice\.ssh` would have stripped to a relative path that exposes the OS user name. **Fix F:** the §7 corpus example claimed "current behaviour" but showed post-fix output with a value-only query redaction that §4.2 never extends to `PathMode::Permission`. It now states today (`Hidden`), after WS-3 (`cd . && curl -H [redacted] [redacted]`), and the conditional C18a variant. |
| 4 | Pi `[path]` unreproduced and captured first; C18 query-value and path-secret fixes with canaries | §1 row 3, §2.2 G6, §4.2, WS-3 | **Resolved.** The capture-first rule, the `HomePrefix::shorten`-in-`PathMode::Diagnostic` fallback, value-only query redaction, and the Slack/Discord/Telegram detectors with `corpus_data.rs` canaries are all explicit deliverables. |
| 5 | Idle park: C19–C21 analysis, log-driven reproduction, mailbox latch or priority; unconditional `reader.rs` downgrade | §1 row 5, §2.2 G7, §4.3, WS-0, WS-3 | **Resolved.** `reader.rs:36-40,60` are `tracing::warn!` today, and the downgrade is in WS-0 with no condition attached. The latch is consulted only when `shutdown_requested && durable_completed`. `observability.rs:131-142` (`ProtocolFailure`, `Failure`, completed → `Recover`) stays green, and `durable_cancelled` → `Retain` is preserved (`observability.rs:36-45`). |
| 6 | Titles: correct mechanism and example; no backtick stripping | §4.4, WS-3 | **Resolved, plus a caution.** Word-granular truncation, with grapheme cutting only for an over-long first word, matches `prompt.rs:76-106` / `:92-103`. Balanced backticks are kept. Added: a quote counts as an opener only at a word start, so `don't` and `Pi's` are never trimmed. |
| 7 | Access durability built on `chat_access_choices` / `carry_chat_access` + confirmation token; loud `AccessDowngrade`; C23/C24 reproduced first | §4.5, §5.3, WS-4 | **Resolved, with 1 fix.** All cited sites were confirmed (`chat_access.rs:16-34`, `session_access.rs:100-134`, `chat.rs:235-286`, `access_policy.rs:247-258`). **Fix G:** §5.3 keyed `PrepareAccessMode` / `GrantAccessMode` by `chat_id` and stored grants in the draft table, but confirmation tokens are **session-keyed** (`chat_access_confirmations.session_id PRIMARY KEY`, `prepare_chat_access(session_id, ..)`). The spec now keeps them session-keyed and adds a non-granting `DraftAccessMode`. A permissive draft reaches session 1 only through prepare → native dialog → grant, exactly as `applyChatAccessDraft` does today (`sessionAccessActions.ts:115-123`). The draft DDL must also follow the module's `STRICT` / `CHECK` / row-cap style. |
| 8 | §5.1: L4, no service edge, honest `rusqlite` stance, `NO_DIRECT_SQL_CRATES`, `docs/architecture.md` §7 | §5.1, WS-4 | **Resolved.** L4 sits below `sage-acp-service` (L5), so there is no cycle. The forbidden edges are listed, `NO_DIRECT_SQL_CRATES` (`cargo-layering-policy.mjs:9-13`) gets the new entry, `docs/architecture.md` §7 (line 89) is updated, transitive `rusqlite` is stated honestly, and the "milliseconds / no tokio" claims are gone. |
| 9 | §5.2–§5.4: one `TurnBlock` set, `AcpChatPage` surfaces, `BoundedVec`, per-turn memoisation, delta mapping, safe `ChatIntent` | §5.2–§5.4, WS-4 | **Resolved, with 1 fix.** There is one 21-variant enum (count confirmed). Every `AcpChatPage` field (`projection.rs:398-438`) and every `TurnProjection` surface (`items`, `activities`, `browser_operations`, `browser_operations_collapsed`, `session_activities`) is accounted for. The bounds match (`sessions` 32, `turns` 20), and `SESSION_NOTICES_MAX = 16` (`session_event.rs:13`) exactly matches `BoundedVec<SessionNoticeView, 16>`. The memo key `(SageTurnId, EntityRevision)` exists (`TurnProjection.revision`), and `ProjectionDeltaV1` carries `turn_id`, `turn_revision`, `items` and `item_appends`. `SendPrompt` has no `access_mode` and carries the idempotency and staleness fields. **Fix H:** the "any revision gap → `DeltaMismatch`" rule would force constant full resyncs, because today's consumer (`acpProjectionDelta.ts:16-90`) does no gap check and store writes without deltas also advance `projection_revision`. The contract now matches the current TS rejection rules exactly (identity, turn presence, append item/revision/offset, 256 KiB cap). |
| 10 | §6: WS-1 ∥ WS-3 ∥ WS-2-lite; idle park after reproduction; WS-4 after §5; worktrees; G10 and CSS/ARIA immediately | §6, WS-0..WS-6 | **Resolved, with 1 fix.** The graph, the worktree concurrency rule, and WS-0 (G10 at `acpTurnState.ts:241`, `global.css:211`, `SettingsResourcesPage.tsx`, `EditorChatPopover.tsx`, ARIA) all check out. The OS labels are right: `ci.yml` runs `rust.yml` on `ubuntu-latest`, and `main.yml` runs it on `["windows-latest","macos-latest"]`. **Fix I:** `main.yml` runs only on pushes to `main` (plus nightly/manual runs), so a PR gate needs `gh workflow run main.yml --ref <branch>`. WS-6 now says so. |
| 11 | §1: re-label unverified root causes; fix row-2 (C31) classification | §1 table | **Resolved.** Rows 3, 4 and 5 are labelled hypotheses, and each verified row cites a line or a probe. The Pi access row is now "Rust + TS access state". |

### 9.3 Pass 2 In-Place Corrections (Summary)

| ID | Section(s) | Correction |
|---|---|---|
| A | §3.1 code | Removed the non-existent, redundant `same_core` clause. SemVer `Ord` already orders prereleases of `min` below it. |
| B | §3.1 table | Antigravity and Pi "`< min`" cells now describe today's admission refusals. Behaviour is unchanged. |
| C | §3.1 IMPORTANT, WS-1 | `ReleaseVersion` moves to `sage-acp-protocol` (L1) with a re-export. `codex_characterisation` switches to `characterise_floor`. Boundary test list added. |
| D | §1, §2.2, §4.1, WS-3 | Caller count corrected to **10 production callers in 3 binding crates**. |
| E | §4.1 | Lexical root stripping collapses `..`, compares Windows prefixes case-insensitively, and requires the path to stay strictly under the root. |
| F | §7 | Corpus example now separates today's output, post-WS-3 output, and the conditional C18a variant. |
| G | §4.5, §5.3 | Confirmation tokens stay session-keyed. The draft records only the chosen mode and never grants. New non-granting `DraftAccessMode` intent. DDL style constraints added. |
| H | §5.3 | Delta contract matches today's `applyDeltaToPage`. Revision gaps alone are not mismatches. |
| I | WS-6 | `main.yml` must be dispatched on the PR branch for the Windows/macOS gate. |
| — | §4.4 | Apostrophe caution for the unbalanced-opener rule. |
| — | Companion §11.2–§11.5, Status | §11.2 no longer claims "empirically validated" or "measured" for owner-reported figures. §11.3 B1 maintenance is labelled a Spike B hypothesis. §11.4 kill criteria point at the like-for-like idle baseline, and its title and access bullets match C22–C24. §11.5 #5 and #6 are marked resolved. |

**Errata to the Rev 1 audit (§8, kept intact as the record):** C2 called Antigravity's `1.5.1` floor "invented". It is a real **admission** floor (`ANTIGRAVITY_MIN_VERSION`, `antigravity.rs:19`), but not a characterisation floor, so the §8.4 #1 outcome stands. C4 said "only Claude refuses". Antigravity and Pi also refuse below their admission floors. Only Codex and OpenCode degrade. C16 said "12 production callers in 4 binding crates". The census is 10 in 3.

### 9.4 Residual Non-Blocking Notes for Implementers

- **`NewerThanTested` labels:** prereleases between `min` and `tested` (for example `0.168.0-alpha.1`) are labelled `NewerThanTested`. Gating is correct. If any UI copy says "newer than tested", it will be slightly inaccurate for these builds, so check the wording once in WS-1.
- **WS-4 reproduction gate:** C23 and C24 must still be separated by an Akaza log before the draft table or `AccessDowngrade` lands. The two fixes are independent, so either may ship first once the cause is known.
- **Evidence:** the owner-reported Akaza figures are still uncommitted. WS-6 must commit both baselines before Phase 2 uses them.

### 9.5 Sign-Off

| Item | Status |
|---|---|
| WS-0 (G10, `reader.rs` `debug!`, 5 UI fixes) | **GTG**: start now |
| WS-1 (floor policy, 8 sites, `TurnAccessRefused` test) | **GTG** (with §9.3 A–C) |
| WS-2-lite (Tier-B triage, Claude `initialize`, daily drift CI) | **GTG** |
| WS-3 permission and diagnostic redaction, titles | **GTG** (with §9.3 D–F) |
| WS-3 idle park | **GTG to reproduce**. Code change only after the Akaza checkpoint is captured. |
| WS-4 (`sage-ui-model`, access durability) | **GTG** (with §9.3 G–H). Access fix after C23/C24 reproduction. |
| WS-5 | **GTG** after WS-4 |
| WS-6 | **GTG** (with §9.3 I) |

*Reviewer: Claude Opus 5.5 (High). Pass 2 verification against `b9e6a7ba8` on 2026-12-10. No production or test code was modified.*
