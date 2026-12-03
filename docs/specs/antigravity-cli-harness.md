# Antigravity CLI (`agy`) Harness Integration — Engineering Specification

- **Status**: Approved (explicit LGTM from `agy-researcher` #13 & `sage-auditor` #14; zero unresolved P0/P1/P2 gaps)
- **Target Repo**: `d:\Sage`
- **Primary Runtime**: Native `agy acp` (out-of-process Standard ACP v1+ stdio server)
- **Characterised CLI Baseline**: `agy v1.5.19` (minimum admitted version `1.5.1` for unrestricted 3P model access; `1.5.16+` unlocks forwarded subagent elicitations and leading-`/` attachment preservation)
- **Author**: `spec-author` (incorporating codebase audit #5, T3 Code reference research #6, Antigravity CLI/SDK/ACP live probe #7, and adversarial reviews #10 & #11)

---

## 1. Executive Summary & Architecture Decision Record (ADR)

### 1.1 Goal

Integrate Google Antigravity CLI (`agy`) into Sage as a first-class, out-of-process curated harness (`harness_id: "antigravity"`, `binding_id: "antigravity-acp"`) while upgrading Sage's generic Standard ACP runtime (`src-tauri/src/acp/bindings/standard_acp/`) so that every protocol improvement (`session/load`, `session/resume`, dynamic `configOptions`/`modes`, `elicitation/create`, safe `fs/read_text_file`, mid-turn steering, streaming coalescing, usage/quota reporting, HTTP/SSE MCP, and `additionalDirectories`) benefits **all** Standard ACP harnesses (Antigravity, OpenCode, and user-defined Custom ACP agents) with **zero harness-name protocol branching**.

### 1.2 ADR-001: Native `agy acp` vs. Python SDK (`google-antigravity`)

**Decision**: Use **`agy acp`** (Google's native Go binary speaking Standard ACP over JSON-RPC 2.0 NDJSON stdio) as the sole production runtime path. Do **not** build a Python SDK (`google-antigravity`) bridge as the primary adapter.

#### Capability Comparison Matrix (Verified Against Live `agy v1.5.19` & Upstream SDK)

| Capability | Native `agy acp` (Selected Primary) | Headless `agy -p` (Metadata Probes Only) | Python SDK `google-antigravity` (Rejected as Primary) |
| --- | --- | --- | --- |
| **Packaging & Dependencies** | User-installed standalone Go binary (`agy.exe` / `agy`). Zero Python runtime, zero bundled binaries in Sage (`scripts/package-resource-policy.mjs` compliant). | Same binary; read-only `num_turns: 0` commands only. | Requires Python 3.10+ runtime + PyPI `google-antigravity` wheel bundling a separate compiled `localharness` Go gRPC binary. |
| **Authentication** | Full parity: `oauth-personal` (Free/Pro/Ultra), `oauth-business` (Gemini Enterprise / BYOID / WIF), `gemini-api-key`, `agent-platform` (Vertex AI ADC), `terminal-login` (`agy acp --login`, advertised when client sends `auth.terminal: true`), shared OS keyring. | Reuses same OS keyring credentials. | **No OAuth** (`oauth-personal`/`oauth-business` unavailable). Only `GEMINI_API_KEY`, Vertex AI ADC, or local LiteRT/OpenAI endpoints. |
| **Models (incl. 3P)** | All 20+ account models discovered live via `session/new` (`models` + `configOptions`), including Gemini 4 (Neon/Carbon/Hydrogen), Orchestrator, and **3P Claude 5.5 Opus/Sonnet** (restriction lifted for all ACP clients in CLI `v1.5.1`, verified live with `clientInfo.name = "sage-probe"`). | `agy models` returns fast tab-separated catalog of all 20 account models without starting a session or LLM turn. | **No 3P models**; Gemini/Vertex/local models only. |
| **Session Lifecycle** | `session/new`, `session/load` (with history replay), `session/resume` (no replay), `session/list`, `session/close`, `additionalDirectories`, `session/cancel`, mid-turn steering. (No `session/fork`.) | N/A for live session transport. | `LocalAgentConfig` (`CREATE_ONLY`, `RESUME`, `CREATE_OR_RESUME`), gRPC `Conversation`. |
| **Slash Commands & Skills** | Live `available_commands_update`: all 15+ built-ins (`/swarm`, `/plan`, `/compact`, `/goal`, `/schedule`, `/browser`, `/grill-me`, `/teamwork`, `/learn`, `/boost`, `/run-workflow`) + user/workspace/plugin skills. Preserves leading `/` with attached files/images (`v1.5.15+`). | Read-only `/usage`, `/credits`, `/effort`, `/model` return structured JSON with `num_turns: 0`. | **Only `BuiltinSlashCommandName.PLAN`**. No `/swarm`, `/compact`, `/goal`, `/teamwork`, `/grill-me`, `/learn`, or `/boost`. |
| **Permissions, Modes & Elicitation** | Native `modes` & `configOptions` (`default`, `accept-edits`, `auto`, `plan`), `session/request_permission`, `elicitation/create` forms (including forwarded subagent/workflow questions in `v1.5.16+`), `--sandbox`. | N/A | Declarative Python policies & `AskQuestionHook`; requires custom gRPC-to-ACP translation layer. |
| **MCP & Customizations** | Auto-loads user/workspace/plugin skills, rules, hooks, global MCP + per-session ACP `mcpServers` (stdio + HTTP/SSE with `--process-per-session`). | N/A | Python tools + `McpStdioServer`/`McpStreamableHttpServer`. |
| **Swarm (`/swarm`)** | First-class built-in `/swarm` command + 4 swarm tools (`swarm`, `post_message`, `read_board`, `swarm_wait`) + forwarded subagent prompts (`v1.5.16+`). | N/A | Not available via `BuiltinSlashCommandName`. |

**Future Opt-In Path for Python SDK**: Only revisit `google-antigravity` if Sage later introduces a separate opt-in **"BYO-Key / Local LiteRT / Custom Python Agent"** workflow where users explicitly want local on-device LiteRT models or programmatic Python tool hooks outside OAuth accounts. Even then, it would live as an isolated user-installed or optional binding rather than replacing `agy acp`.

### 1.3 ADR-002: Curated Read-Only CLI Metadata Probes (Boundary Justification)

`AGENTS.md` mandates: *"Do not branch protocol behavior on harness names outside curated installation metadata."*

Two capabilities exist in `agy` CLI today that ACP v1 does **not** yet expose over `initialize` / `session/update`:
1. **Pre-session model catalog** (needed by Sage's new-chat Composer model picker before any `session/new` is opened): `agy models` (fast stdout table of slugs + display names; zero LLM calls).
2. **Account quota windows (`weekly` / `5h`), plan description & AI credits** (ACP `usage_update` only reports session context window `used`/`size`): `agy -p "/usage" --output-format json` and `agy -p "/credits" --output-format json` (verified live: `num_turns: 0`, structured JSON, zero LLM calls).

**Architectural Boundary**:
- Both probes live strictly behind Sage's **existing curated binding metadata boundary** (`BindingRecord::launch_models(probe)` and `BindingRecord::probe_usage()` / `known_probed_usage()` in `src-tauri/src/acp/bindings/registry/record.rs`), following the exact precedent set by:
  - `src-tauri/src/acp/bindings/claude/sdk/probe.rs` (reviewed spawn module)
  - `src-tauri/src/acp/bindings/codex/discovery/probe.rs` (reviewed spawn module)
  - `src-tauri/src/acp/bindings/pi/probe.rs` (reviewed spawn module)
- Every probe runs in a dedicated reviewed module (`src-tauri/src/acp/bindings/standard_acp/antigravity_probe.rs`, registered in `reviewedSpawnModules` in `scripts/check-policy.mjs`) with strict bounds (10s timeout, 64 KiB stdout/stderr cap, process-tree reap on timeout, cached per `binding_digest`, never run on the UI thread).
- **Zero protocol branching**: Once a session is live, `StandardAcpRuntime` speaks pure protocol-driven ACP and never inspects vendor `_meta.antigravity.*` keys. If `agy acp` later adds native quota/model pre-session RPCs, the CLI probe degrades cleanly or can be retired without touching `StandardAcpRuntime` or WebView UI.

---

## 2. Sage Product Invariants & Policy Compliance Matrix

### 2.1 Compliance Matrix

| Invariant / Gate | Source | Enforcement Mechanism in This Spec |
| --- | --- | --- |
| **ACP first-class, out-of-process, harness-first** | `AGENTS.md` | `agy acp` spawns out-of-process via `PlatformSupervisor` + `LaunchSpec` (Windows Job Object / Unix process group); models derive from selected harness (`agy models` + `session/new`). |
| **No harness-name protocol branching** | `AGENTS.md`, `docs/harness-render-contract.md` | All ACP features (`load`/`resume`, `configOptions`, `modes`, `elicitation`, `fs/read_text_file`, `Steer`, `available_commands_update`, `Usage`, `TurnSpend`, `additionalDirectories`) are driven by `initialize` / `session/new` capability advertisements and generic `StandardAcpProfile` declarative fields — zero `if harness == "antigravity"` and zero `_meta.antigravity` lookups inside `StandardAcpRuntime`, `StandardAcpTranslator`, store, or WebView `src/`. |
| **No harness-specific fields/labels/raw `_meta` in transcript UI** | `docs/harness-render-contract.md` | `StandardAcpTranslator` maps everything into `NormalizedPayload` (`Text`, `ThoughtSummary`, `ToolCall`, `FileChangeDiff`, `PlanEntries`, `Usage`, `PermissionRequest`, `Collaboration`, `Error`). Vendor `_meta` is stripped by `SessionConfig::from_wire` and never placed in payloads. Absolute paths are mapped through `ResourceMapper`. |
| **Rust & SQLite own durable truth; WebView disposable** | `AGENTS.md` | Sessions, turns, items, file snapshots, config choices (`acp_session_config_choices`), catalog capabilities (`035_catalog_capabilities.sql`), terminal reasons (`acp_turn_terminal_reasons`), and quota/spend (`ProviderUsageStore`) persist in Rust/SQLite. WebView fetches bounded projections via IPC. |
| **Module size `<= 400` non-comment lines** | `scripts/check-policy.mjs:632` | Every new or modified `.rs` / `.ts` / `.tsx` production file is decomposed into focused submodules (`<= 350` non-comment lines target, hard cap `400`). Explicit extraction plan in §4.1 addresses the 5 existing near-limit files (`attached_context.rs` 399, `registry/record.rs` 395, `ingress.rs` 389, `commands.rs` 386, `translator.rs` 379). No exceptions added to `productionLineExceptions`. |
| **Frozen ACP transport parity allowlist** | `scripts/acp-transport-parity.mjs:10-38`, `scripts/check-policy.mjs:646` | Internal-only runtime capabilities (like `additional_directories`) stay inside `StandardAcpRuntime` and are **not** added to `CapabilitySnapshotV1`. Any WebView-visible capability (`multi_agent_board` in Phase 2, future `mcp_apps`) explicitly updates `CapabilitySnapshotV1`, `src/domain/acp.ts` (`AcpCapabilitySet`), and `FROZEN_ACP_TRANSPORT_FIELDS` in `scripts/acp-transport-parity.mjs`. |
| **Reviewed spawn modules only** | `scripts/check-policy.mjs:21-86,188-193` | Live `agy acp` spawns through existing `PlatformSupervisor` (`src-tauri/src/acp/process/`). Only the bounded metadata probe (`src-tauri/src/acp/bindings/standard_acp/antigravity_probe.rs`) is added to `reviewedSpawnModules` with documented rationale. |
| **Forbidden crates & unbounded primitives** | `scripts/check-policy.mjs:455-475,609-617` | Zero `agent-client-protocol` crate, zero `git2`, zero `mpsc::unbounded_channel`, zero `AsyncBufReadExt::lines`, zero `EnvFilter`/`RUST_LOG`, all Cargo deps workspace-pinned (`Cargo.toml`). |
| **No bundled binaries / external resources** | `scripts/package-resource-policy.mjs` | Zero external binaries (`externalBin` stays empty) and zero additions to `bundle.resources` (remains pinned strictly to Pi's `extension.mjs`). User installs `agy` externally via curated install command. |
| **Strict Tauri CSP & frontend security** | `scripts/check-policy.mjs:88-93,239-289,396-435` | Production `script-src 'self'` and exact `connect-src` oracle stay untouched. Zero `dangerouslySetInnerHTML`, `innerHTML`, `eval`, or `new Function`. Any HTML artifact stays inside `ArtifactHtmlView` (`sandbox="allow-scripts"`, `default-src 'none'`). |
| **Bounded queues, scans, transcripts, lists** | `AGENTS.md`, `crates/sage-core/src/limits.rs` | Reuse `LIMITS` (`frame_bytes: 1 MiB`, `items_per_turn: 512`, `egress_frames: 64`, `frontend_retained_turns: 100`) plus strict caps on `configOptions` (max 16 options, 64 choices, 256-char labels), `fs/read_text_file` (512 KiB), `session/list` (200 sessions), quota windows (`MAX_USAGE_WINDOWS = 8`), and Phase 2 board reads. |
| **WebView bundle & runtime budgets** | `docs/performance/budgets.json` | 0 B added to `initial` (`97,452 B` cap) or `agentOneChat` (`207,700 B` cap) static closures. New UI (`AcpAuthMethodPicker.tsx`, Phase 2 `MultiAgentBoardSurface.tsx`) loads behind `lazyParts` with explicit `lazyFeatureChunks` caps, respecting `HarnessSignInStatus.tsx` (`2790 B`), `AgentResourcesPopover.tsx` (`3680 B`, 219 B headroom), and `webTotalJsGzipBytes` (`461,200 B`); heavy inactive views unmount/sleep. |
| **Agent / Editor mode separation** | `AGENTS.md` | Agent view keeps project/chat nav on left, 1–2 Chat panes center, chat-scoped files/diffs/Preview/artifacts/subagents/board on right. No Explorer/Search/Git/Problems/Outline chrome in Agent mode. |

### 2.2 Reference Architecture Decisions: T3 Code Patterns Adopted vs. Rejected

| Pattern from T3 Code (`pingdotgg/t3code`) | Disposition in Sage | Rationale |
| --- | --- | --- |
| Native `agy acp` stdio transport over custom SDK wrapper | **Adopted** | Preserves OAuth, 3P models, `/swarm`, and zero Python dependency. |
| Capability-driven degradation & honest permissions (`OrchestrationV2ProviderCapabilities`) | **Adopted** | Matches Sage's `CapabilitySnapshotV1` and prevents fake feature/permission promises. |
| Bounded ACP `configOptions` normalization (max 16 options, 64 choices, 256-char labels), `"Default"` sentinel, lazy `config_option_update` tolerance | **Adopted** | Protects WebView/SQLite from unbounded wire payloads and handles Antigravity's dynamic/lazy option updates cleanly. |
| Canonical symlink-safe path containment (`realpath` ancestor checks, fail-closed on unknown paths) | **Adopted** | Extends `standard_acp/runtime/ingress/path.rs` to cover `fs/read_text_file` and multi-root workspaces. |
| Streaming text delta coalescing (50ms flush cadence; immediate first chunk & terminal close) | **Adopted** | Prevents quadratic SQLite WAL churn while preserving Sage's cumulative-snapshot store contract. |
| Slash-command hygiene: leading `/` context suppression + capability-gating `/compact` and `/goal` on `available_commands_update` | **Adopted** | Prevents injected context wrappers from breaking native `agy` slash commands; zero harness-name checks. |
| Gemini `cachedReadTokens` accounting clamp & normalized `usage_limit` failure class with `resetAt` | **Adopted** | Ensures accurate token ledgers in `ProviderUsageStore` and clean rate-limit banners in `SessionNoticeStrip`. |
| Deterministic NDJSON ACP replay fixtures (`<workspace>` placeholder) + frame barrier gates (`ProviderReplayGate`) | **Adopted** | Enables deterministic race/cancel/steer testing without sleeps or retries, faking only the process edge. |
| 12,748-line `adapter.ts` monolith + 45 `AcpAdapterV2Flavor` hooks & 5,087-line schema file | **Rejected** | Violates Sage's `<= 400` non-comment line limit (`check-policy.mjs`) and smuggles harness-name branching back in. |
| Per-agent shims inside generic ACP Registry (7 vendor shims + hardcoded error codes) | **Rejected** | Violates `AGENTS.md` ban on harness-name protocol branching. |
| Scraping private on-disk protobuf session internals (`AntigravityChildWork.ts` reading `~/.gemini/antigravity*` protobufs) | **Rejected** | Brittle across CLI releases and violates Sage's protocol-boundary hygiene. |
| Client-side permission emulation (`default` mode auto-answering to fake `full-access` / `auto-accept-edits`) | **Rejected** | Violates Sage's truthful `access_policy.rs` contract; never claim native enforcement that the harness rejected. |
| Auto-downloading 1.25+ GiB managed `agy` binaries | **Rejected** | Violates `scripts/package-resource-policy.mjs` and Sage's user-installed CLI discovery model. |

---

## 3. Curated Installation Metadata, Discovery, Auth & Model Derivation

### 3.1 Domain & Discovery Metadata (`sage-domain` & `harness_discovery`)

1. **`crates/sage-domain/src/harness.rs` & WebView Brand Registry**:
   - Extend `HarnessBrand` with `Antigravity` (serializes as `"antigravity"` under `#[serde(rename_all = "lowercase")]`).
   - Mirror `"antigravity"` in `src/domain/harness.ts` (`HarnessBrand` union at L53) and add its SVG brand icon in `src/ui/PickerLogo.tsx` (`data-harness-icon` at L10, L19), keyed strictly on `HarnessDefinition.brand` (curated install metadata, never harness ID strings).
2. **`src-tauri/src/harness_discovery.rs`**:
   - Add `HarnessExecutable::Antigravity`.
   - Add `InstallLayout::Antigravity`.
   - Add official OS-specific curated install command constants (per `https://antigravity.google/docs/getting-started.md`):
     - Windows (PowerShell): `irm https://antigravity.google/cli/install.ps1 | iex`
     - macOS / Linux: `curl -fsSL https://antigravity.google/cli/install.sh | bash`
   - Add `KnownHarnessSpec` entry to `KNOWN_HARNESS_SPECS`:
     - `id: "antigravity"`
     - `executable: HarnessExecutable::Antigravity`
     - `install_layout: InstallLayout::Antigravity`
     - `sign_in: Some(KnownHarnessSignIn { command: "agy acp --login", hint: "Sign in to your Google Antigravity account, or configure GEMINI_API_KEY / Vertex ADC.", status_check: None })`
     - `brand: Some(HarnessBrand::Antigravity)`
     - `known_commands: None` (live commands arrive via `available_commands_update`)
     - `install_command: Some(ANTIGRAVITY_INSTALL_COMMAND)`
     - `config_dir_env_var: None` (`agy` stores state under `~/.gemini/antigravity-cli/`).
3. **`src-tauri/src/harness_discovery/validation.rs`**:
   - `expected_basenames(HarnessExecutable::Antigravity)`:
     - Windows: `&["agy.exe"]` (native standalone Go binary; excludes `.cmd`/`.bat` so `validate_direct_launch` passes cleanly).
     - Unix (macOS / Linux): `&["agy"]`.
4. **`src-tauri/src/harness_discovery/candidates.rs`**:
   - `known_install_roots(InstallLayout::Antigravity)`:
     - Windows (`known_install_roots_from_windows_env`): `%LOCALAPPDATA%\agy\bin`, `%USERPROFILE%\.local\bin`.
     - macOS / Linux (`known_install_roots_from_home`): `$HOME/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`.
   - Precedence remains unchanged: `DiscoverySource::Override` (Settings binary path override) -> `DiscoverySource::Path` -> `DiscoverySource::KnownInstallRoot`, all validated via `authentic_harness_file` (local fixed/removable drive only, no UNC paths, no symlinks/reparse points on the leaf binary).
5. **`src-tauri/src/harness_discovery/parsing.rs`**:
   - Parse `agy --version` output into `HarnessVersion { major, minor, patch }` (accepts dotted numeric `1.5.19` and prefixed forms such as `agy 1.5.19` or `antigravity 1.5.19`, matching `StandardAcpVersionShape::DottedNumeric`).

### 3.2 Catalog Entry, Curated Profile, Binding Registration & Characterisation

1. **`src-tauri/src/harnesses/curated_entries.rs`**:
   - Add `"antigravity"` entry to `HarnessCatalog::definitions_for`:
     - `id: "antigravity"`, `name: "Antigravity"`, `description: "Launches the discovered local Antigravity CLI over its native ACP transport."`, `install_state: self.install_state("antigravity").as_str()`, `source: "builtIn"`, `protocol: self.registered_protocol("antigravity")`.
   - Update catalog projection unit tests in `curated_entries.rs` (expected ID list, `HarnessBrand::Antigravity`, `bindingId: "antigravity-acp"`, `requiresProjectRoot: false`, `signIn` guidance).
2. **`src-tauri/src/acp/bindings/standard_acp/profile.rs`**:
   - Extend `StandardAcpProfile` with strictly **declarative, protocol-level** fields (no harness-specific logic):
     - `http_mcp_arg: Option<&'static str>` — extra CLI flag appended when `McpAdmission` includes any HTTP/SSE MCP server (`Some("--process-per-session")` for Antigravity, `None` for others).
     - `sandbox_arg: Option<&'static str>` — CLI flag appended when OS sandbox launch option is enabled (`Some("--sandbox")` for Antigravity).
     - `add_dir_arg: Option<&'static str>` — CLI flag repeated for secondary project roots (`Some("--add-dir")` for Antigravity).
     - `mode_governed_access: bool` — `true` when access enforcement delegates to the harness's advertised ACP session modes (`modes` / `configOptions[category=="mode"]`) instead of Sage's OpenCode/custom client-side policy.
   - Add `"antigravity"` `StandardAcpProfile` to `PROFILES`:
     - `harness_id: "antigravity"`, `binding_id: "antigravity-acp"`
     - `launch: StandardAcpLaunch::DirectExecutable`
     - `fixed_args: &["acp"]`, `version_probe_args: &["--version"]`, `version_shape: StandardAcpVersionShape::DottedNumeric`
     - `client_capabilities: StandardAcpClientCapabilities { read_text_file: true, write_text_file: false }`
       - **Critical rationale (`write_text_file: false`)**: In `accept-edits` and `auto` modes, `agy acp` performs workspace file writes natively under its own mode/sandbox/diff engine without emitting `session/request_permission`. Setting `write_text_file: true` would conflict with `client_fs.rs:98-107` (which requires a written single-use `self.permissions` approval for the sole pending tool and enforces a 256 KiB cap), causing every edit to fail with `-32000` (`noMatchingWrittenApproval`). Leaving `write_text_file: false` keeps `agy acp`'s native atomic writes + inline diff streaming working seamlessly while `read_text_file: true` activates once `client_fs_read.rs` lands in AGY-06.
     - `package_manifest: None` (standalone Go binary, not an npm shim)
     - `other_tool_label: "Tool"` (respects `harness-render-contract.md` ban on harness names as tool labels)
     - `task_tool_lifecycle: true`, `vendor_updates: &[]`
     - `passthrough_env: ANTIGRAVITY_PASSTHROUGH_ENV`:
       - `GEMINI_API_KEY`, `GOOGLE_GEMINI_BASE_URL`, `AGY_ADC_AUTH`, `GOOGLE_CLOUD_PROJECT`, `GOOGLE_CLOUD_LOCATION`, `GOOGLE_CLOUD_QUOTA_PROJECT`, `GOOGLE_APPLICATION_CREDENTIALS`
     - `remediation: "Run agy acp --login in a terminal, or configure GEMINI_API_KEY / Vertex AI ADC."`
     - `agent_label: "Antigravity"`, `session_mode: None`, `launch_policy: StandardAcpLaunchPolicy::Inherit`
     - `elicitation: true`, `authenticate_on_auth_required: true`, `close_characterised: true`
     - `http_mcp_arg: Some("--process-per-session")`, `sandbox_arg: Some("--sandbox")`, `add_dir_arg: Some("--add-dir")`, `mode_governed_access: true`.
3. **`src-tauri/src/acp/bindings/standard_acp/antigravity.rs` (new, <= 240 lines)**:
   - `pub(crate) const ANTIGRAVITY_BINDING_ID: &str = "antigravity-acp";`
   - `pub(crate) const ANTIGRAVITY_MIN_VERSION: &str = "1.5.1";` (minimum release where 3P models opened to all ACP clients; versions below fail with `AntigravityAdmissionUnavailable::VersionUnsupported` -> `HarnessUnavailableReason::VersionTooOld` with `refused_below: Some("1.5.1")`).
   - `pub(crate) const ANTIGRAVITY_TESTED_VERSION: &str = "1.5.19";` (characterised baseline in `characterisation.rs`; `1.5.1..1.5.19` -> `Uncharacterised`; `1.5.19` -> `Characterised`; `> 1.5.19` -> `NewerThanTested`).
   - `AntigravityBindingRegistration` mirrors `OpenCodeBindingRegistration`: validates direct binary (`StandardAcpArtifactProvenance::Direct`, `authentic_harness_file`, SHA-256 + `byte_len` pinned at discovery and revalidated before every launch), implements `StandardAcpBindingSource`, and holds bounded caches for `launch_models` and `known_probed_usage` keyed by `binding_digest`.
4. **`src-tauri/src/acp/bindings/registry.rs`, `registry/record.rs`, `registry/record/admission.rs` (new), `registry/record_reason.rs`, `registry/record/models.rs`, `registry/standard_acp.rs`**:
   - Add `antigravity: BindingRecord` to `BindingRegistry` (and include it in `for_harness` and `route`).
   - Add `Admission::Antigravity(Arc<AntigravityBindingRegistration>)` and `RegistryAdmissionUnavailable::Antigravity(AntigravityAdmissionUnavailable)`.
   - Extract `Admission` dispatch helpers from `registry/record.rs` (currently 395/400 lines) into `registry/record/admission.rs` so `record.rs` stays well below 400 lines.
   - Add `ModelProvider::CuratedCliProbe` so `BindingRecord::launch_models(probe)` calls `registration.launch_models(probe)` and `BindingRecord::probe_usage()` / `known_probed_usage()` delegate cleanly.
   - Add `AuthProvider::StandardAcp` so catalog/settings surfaces know the binding supports generic ACP `authMethods` authentication.
   - Add `launch_effort: Some(standard_acp::launch_effort_option)` using `config_id = "thought_level"` so pre-session effort selection (`low`/`medium`/`high`/`xhigh`/`max`) maps cleanly into a `ConfigMutation` for `thought_level` on session start.
   - **Curated Capability Ceiling (`registry/standard_acp.rs:38-73`)**: Because session activation and `store/catalog_capabilities.rs:43` **intersect** runtime capabilities against `BindingRecord.supported_capabilities`, raise `registry/standard_acp.rs::capabilities()` to admit the full Standard ACP capability ceiling (`resume_session: true`, `load_session: true`, `native_session_compact: true`, `native_session_import: true`, `goal: GoalCapabilities { set: true, ..Default::default() }`, `active_turn_steer: true`, `prompt_images: true`, `model_count: 128`, `config_count: 16`) as each milestone lands, while keeping `StandardAcpRuntime`'s per-session `initialize` / `session/new` / `available_commands_update` negotiation strictly fail-closed (`false` / `0` unless explicitly advertised by the live agent).

### 3.3 Out-of-Process Launch Spec & Containment

`AcpLaunchAuthority::from_admitted_binding` (`src-tauri/src/acp/bindings/standard_acp/launch.rs`) constructs the `LaunchSpec`:
- **Executable**: Canonical path to `agy.exe` (Windows) / `agy` (macOS/Linux), revalidated immediately prior to spawn by `AdmittedStandardAcpBinding::revalidate()` (file size + SHA-256 digest match, regular non-symlink local file) and again by `PlatformSupervisor` via `ArtifactExpectation`.
- **Arguments**:
  1. `profile.fixed_args`: `["acp"]`
  2. If `McpAdmission::has_http_or_sse()` and `profile.http_mcp_arg` is `Some(flag)`: append `flag` (`--process-per-session`).
  3. If workspace sandbox setting is active and `profile.sandbox_arg` is `Some(flag)`: append `flag` (`--sandbox`).
  4. (Starting in AGY-09) For each validated additional project root (capped at `MAX_ADDITIONAL_DIRS = 8`) when `profile.add_dir_arg` is `Some(flag)`: append `[flag, canonical_root]`.
- **Environment**: `WINDOWS_PROCESS_BASELINE_KEYS` (on Windows) + `profile.passthrough_env` (read lazily at launch, never persisted in SQLite or logs) + any user-configured passthrough env names.
- **Process Containment**:
  - Windows: `RequiredContainment::EnforcedTree` (Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `TreeLimits::ade_0006a()`).
  - Unix: `RequiredContainment::TrustedCooperativeTree` (process group + SIGTERM/SIGKILL reap within `ProcessDeadlines::ade_0006a()`).
  - **Swarm process-limit note**: Default `windows_job_active_process_limit` is `33` (`crates/sage-process/src/lib.rs`). Because `agy acp` executes `/swarm` workers inside the Go runtime and spawns child processes only for shell tools and stdio MCP servers, 33 is sufficient for typical single-coordinator + MCP + parallel tool shells, but AGY-10 live verification must measure peak active processes under a 4-worker `/swarm` run with MCP tools attached (see Risk Register §6.4 R1).

### 3.4 Access Policy (`src-tauri/src/acp/bindings/access_policy.rs`)

Add `ANTIGRAVITY_ACCESS_MODES: &[NativeAccessMode]` (mirroring `CLAUDE_SDK_ACCESS_MODES` in `claude/access_modes.rs` without any client-side permission emulation):

| `SessionAccessMode` | Label | Native `session_mode_id` | Description | Default Eligible? |
| --- | --- | --- | --- | --- |
| `Ask` | Ask each time | `"default"` | Review permission requests before tool execution. | Yes (fallback when `auto` is absent) |
| `AcceptEdits` | Accept edits | `"accept-edits"` | File edits apply automatically; commands and other tools still ask. | Yes |
| `Plan` | Plan | `"plan"` | Plan without modifying workspace files. | Yes |
| `Auto` | Auto | `"auto"` | Antigravity runs actions judged safe inside the OS sandbox and asks for the rest. | Yes (preferred default **only** when live session advertises `"auto"`) |

**Honest Enforcement Rules**:
- **Dynamic `auto` gating**: `agy acp` omits `"auto"` from `session/new` `modes`/`configOptions` on business accounts or OSes lacking terminal sandbox support (Windows < 11 24H2 Aug 2026). Because `AccessModeCapability.session_mode_id` (`crates/sage-acp-protocol/src/access_mode.rs:46-48`) is already designed so *"the composer offers the mode only while the live session advertises this id"*, Sage hides `Auto` automatically whenever the live session does not advertise `"auto"`, falling back to `Ask` (`"default"`).
- **No `FullAccess` emulation**: Do **not** advertise `FullAccess` unless `--dangerously-skip-permissions` is explicitly launched and verified; never emulate missing modes by auto-answering `default`-mode permission prompts (rejecting T3 Code anti-pattern #4).
- **Permissiveness ordering**: `plan` < `default` < `accept-edits` < `auto`. Spontaneous `current_mode_update` narrowing (e.g., `default` -> `plan`) is admitted; unexpected upward escalation from the harness without user consent fails closed.

### 3.5 Generic ACP Authentication Flow

Upgrade `src-tauri/src/acp/bindings/standard_acp/handshake.rs` and `runtime/auth.rs` so **all** Standard ACP bindings (Antigravity, OpenCode, Custom ACP) share a single generic authentication flow:

1. **Advertise terminal auth capability in `initialize` (`handshake.rs`)**:
   - Include `"auth": { "terminal": true }` inside `initialize.params.clientCapabilities`. Live `agy acp v1.5.19` probing proved `terminal-login` (`{"type":"terminal","args":["--login"]}`) is **omitted** by `agy acp` unless `clientCapabilities.auth.terminal == true` is explicitly sent.
2. **Parse `authMethods` & `description` (`runtime/auth.rs`)**:
   - Live `agy acp v1.5.19` returns:
     - Four untyped methods (`"type"` omitted, so all four parse as `AuthKind::Agent` under `auth.rs:124`): `oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform`.
     - One terminal method (`"type": "terminal"`, `"args": ["--login"]`): `terminal-login`.
     - Other ACP agents may additionally advertise `"type": "env_var"` methods.
   - Extend `AuthMethod` in `auth.rs` to retain a bounded optional `description: Option<String>` with `MAX_DESC_CHARS = 200` (separate from `MAX_FIELD_CHARS = 64` for `id`/`name`, since `agent-platform`'s wire description is 88 characters), so users see each untyped method's explanation (e.g., env-var / Vertex ADC requirements) directly in the picker.
   - Capture `agentCapabilities.auth.logout` (object presence) as a generic sign-out capability.
3. **Multi-Method Refusal & Generic IPC (`authenticate_acp_harness`)**:
   - On JSON-RPC `-32000` (`Authentication required`) from `session/new`, `session/load`, or `session/resume`:
     - When **exactly one** no-input `AuthKind::Agent` method is offered and `attempted == false`, attempt `authenticate` once automatically (preserving existing custom-ACP behavior).
     - When **multiple** methods are offered (as in `agy acp`), **do not guess** between personal OAuth, business OAuth, API key, or ADC. Emit `AdapterRuntimeError::SignInRequired` with a structured `RefusalDetail` + bounded `OfferedAuthMethods` list (`id`, `name`, `description`, `kind`, `terminalArgs`).
   - Add generic IPC command `authenticate_acp_harness(binding_id, method_id)` (`src-tauri/src/commands/acp/standard_auth.rs`, wired in `src-tauri/src/ipc_commands.rs` and `src/services/acpDesktop.ts` + `src/services/acpDesktop.test.ts`):
     - For `AuthKind::Agent`: runs a short-lived contained `initialize` -> `authenticate { methodId }` handshake.
     - For `AuthKind::Terminal`: hands off the curated terminal command (`<binary> <args>`) to Sage's terminal launcher.
   - **Bundle budget discipline**: Because `HarnessSignInStatus.tsx` has a `2,790 B` gzip cap (`docs/performance/budgets.json:117-119`), render the multi-method picker inside its own lazy chunk (`src/features/harness/AcpAuthMethodPicker.tsx` via `lazyParts`, mounted only when an ACP auth refusal carries multiple offered methods).

### 3.6 Pre-Session & Per-Session Model Derivation

1. **Pre-Session (New Chat Draft)**:
   - `antigravity_probe.rs` (in `reviewedSpawnModules`) runs `agy models` with `ProbeLimits` (10s deadline, 64 KiB output cap, 250ms reap timeout), cached in memory keyed by `binding_digest` (invalidated automatically when `agy` binary changes).
   - Output parser reads up to 128 tab-separated lines `<model_id>\t<display_name>`, grouping effort suffixes `-low`, `-medium`, `-high`, `-xhigh`, and `-max` (all supported by `agy --effort` per `docs/cli/commands/effort.md`) into base `ModelOption` families with populated `effort_levels`, while keeping unsuffixed slugs (e.g., orchestrator families) verbatim with `effort_levels: None`.
   - `context_window` stays `None` pre-session (never fabricated) and populates truthfully from `usage_update.size` once a session opens.
   - If `agy models` fails (e.g., user not signed in yet), return `Ok(Vec::new())` and mark `launch_models_unlisted = true` with sign-in hint rather than crashing discovery.
2. **Per-Session (Authoritative Live Negotiation & Ordered Mutation)**:
   - On `session/new`, `session/load`, or `session/resume`, `StandardAcpRuntime` accepts `AdapterCommand::NewSession { native_root, model: Some(model_id) }` (previously rejected at `runtime/commands.rs:197`) and parses `result.models` (`availableModels[]`, `currentModelId`) and `result.configOptions` (`model`, `thought_level`, `mode`).
   - **Strict pre-prompt mutation ordering**: Live `agy acp v1.5.19` probing proved that switching `model` dynamically mutates or removes `thought_level` (e.g., `gemini-4-carbon` shrinks `thought_level` to `[low, medium, high]`; `gemini-pro-orchestrator` removes `thought_level` completely). Therefore, when applying pre-session draft `model` + `effort`:
     1. Send `session/set_config_option` for `model` **first**.
     2. Parse the returned `result.configOptions` from that response.
     3. Only send `session/set_config_option` for `thought_level` if the updated `configOptions` still exposes `thought_level` and advertises the requested level; otherwise skip silently and clear `confirmed_effort = None`.

---

## 4. Generic Standard ACP Protocol Upgrades (`standard_acp/`)

All upgrades below live in `src-tauri/src/acp/bindings/standard_acp/` and shared crates (`crates/sage-acp-protocol`, `crates/sage-db`), with **zero harness-name checks**. Every production file stays strictly `<= 400` non-comment lines.

### 4.1 Module Decomposition & 400-Line Budget Plan

Five existing files touched by this spec are already near `scripts/check-policy.mjs`'s 400-line ceiling and require targeted extraction before adding new logic:

| Existing Near-Limit File | Current Lines | Extraction / Delegation Plan |
| --- | --- | --- |
| `src-tauri/src/acp/attached_context.rs` | 399 / 400 | Extract `effective_prompt` rendering & leading-`/` slash guard into `src-tauri/src/acp/attached_context_render.rs` (~160 lines) in AGY-07. |
| `src-tauri/src/acp/bindings/registry/record.rs` | 395 / 400 | Extract `Admission` dispatch (`admit`, `bound_build`, `launch_models`, `probe_usage`) into `src-tauri/src/acp/bindings/registry/record/admission.rs` (~180 lines) in AGY-02. |
| `src-tauri/src/acp/bindings/standard_acp/runtime/ingress.rs` | 389 / 400 | Delegate `initialize` capability parsing, `session/load`/`resume` responses, and config updates into `runtime/session_ops.rs` and `runtime/config.rs` in AGY-04/05. |
| `src-tauri/src/acp/bindings/standard_acp/runtime/commands.rs` | 386 / 400 | Extract `ResolvePermission` & `resolve_egress` state transitions into `runtime/permission_commands.rs` (~190 lines) in AGY-04/05. |
| `src-tauri/src/acp/bindings/standard_acp/translator.rs` | 379 / 400 | Keep coalescing in `translator/coalesce.rs` and usage/rate-limit accounting in `translator/usage.rs` in AGY-07/08. |

New and updated modules in `standard_acp/` and shared ACP code:

| Module Path | Responsibility | Est. Non-Comment Lines |
| --- | --- | --- |
| `standard_acp/antigravity.rs` (new) | Curated binary admission, SHA-256 revalidation, `StandardAcpBindingSource`, model/usage cache handles | ~220 |
| `standard_acp/antigravity_probe.rs` (new, `reviewedSpawnModules`) | Bounded CLI probes (`agy models`, `agy -p "/usage" --output-format json`, `agy -p "/credits" --output-format json`) + strict parsers | ~250 |
| `standard_acp/handshake.rs` (update) | `initialize` (`elicitation` + `auth.terminal: true`), `session/new`, `session/load`, `session/resume` frame builders (incl. `additionalDirectories`) | ~230 |
| `standard_acp/runtime/config.rs` (new) | Bounded `SessionConfig` parsing (`configOptions`/`modes`/`models`), `session/set_config_option` (`result.configOptions` parsing), `session/set_mode`, `config_option_update`, `current_mode_update`, `"Default"` sentinel, lazy hydration, ordered `model` -> `thought_level` startup | ~290 |
| `standard_acp/runtime/session_ops.rs` (new) | `LoadSession`, `ResumeSession`, `session/list` import with client-side normalized `cwd` filter (cap 200) | ~220 |
| `standard_acp/runtime/permission_commands.rs` (new) | Extracted `ResolvePermission` / `resolve_egress` / `commit_mandatory_egress` handlers from `commands.rs` | ~190 |
| `standard_acp/runtime/steer.rs` (new) | Mid-turn `AdapterCommand::Steer` -> `session/prompt`, `SteerResponse`, non-terminal steer response guard, leading-`/` slash queue guard | ~150 |
| `standard_acp/runtime/ingress/path_norm.rs` (new) | Cross-platform path normalizer (`D:\Sage`, `\\?\D:\Sage`, `/d%3A/Sage`) for `session/list` and `ResourceMapper` | ~130 |
| `standard_acp/runtime/ingress/client_fs_read.rs` (new) | Safe bounded `fs/read_text_file` handler (symlink/reparse-point containment, multi-root check, 512 KiB cap, `line`/`limit`) | ~170 |
| `standard_acp/translator/coalesce.rs` (new) | 50ms streaming text/thought snapshot coalescer + EOF/crash drain via `unfinished_replies()` | ~140 |
| `standard_acp/translator/usage.rs` (new) | `usage_update` + prompt-result `usage` -> `AdapterEvent::TurnSpend`, Gemini `cachedReadTokens` clamp, `usage_limit` error classifier (`UsageLimitNotice` + `TurnTerminalReason::UsageLimit`) | ~180 |
| `src-tauri/src/acp/elicitation_form.rs` (update) | Add structural `qN` / `qN_other` companion-field folding alongside `_meta._askUserQuestionCustomAnswer` | ~360 |
| `src-tauri/src/acp/mcp.rs` + `mcp/http.rs` (new) | Add `McpServerDescriptor::{Http, Sse}` with URL/header validation & secret redaction | ~160 (new) / ~330 (existing) |

### 4.2 `session/load`, `session/resume` & `session/list` Path Normalization

1. **Capability Negotiation (`handshake.rs` + `runtime/session_ops.rs`)**:
   - Read from `initialize` response:
     - `load_session = pointer("/result/agentCapabilities/loadSession") == Some(true)` OR `pointer("/result/agentCapabilities/sessionCapabilities/load").is_some_and(Value::is_object)`
     - `resume_session = pointer("/result/agentCapabilities/sessionCapabilities/resume").is_some_and(Value::is_object)`
     - `close_session = profile.close_characterised || pointer("/result/agentCapabilities/sessionCapabilities/close").is_some_and(Value::is_object)`
     - `native_session_import = pointer("/result/agentCapabilities/sessionCapabilities/list").is_some_and(Value::is_object) && (load_session || resume_session)`
     - Internal runtime boolean `supports_additional_directories = pointer("/result/agentCapabilities/sessionCapabilities/additionalDirectories").is_some_and(Value::is_object)` — kept strictly internal to `StandardAcpRuntime` (not added to `CapabilitySnapshotV1`, preserving `FROZEN_ACP_TRANSPORT_FIELDS`).
   - Persist negotiated `CapabilitySnapshotV1` in `agent_sessions` (existing migration `030_session_capabilities.sql`), intersected cleanly against the updated curated ceiling in `registry/standard_acp.rs::capabilities()`.
2. **Wire Contracts (`runtime/session_ops.rs`)**:
   - `AdapterCommand::ResumeSession { external_session_id, native_root, model }` -> sends `session/resume`:
     ```json
     {"jsonrpc":"2.0","id":2,"method":"session/resume","params":{"sessionId":"<ext>","cwd":"<root>","mcpServers":[...],"additionalDirectories":[...]}}
     ```
     Response yields `AdapterEvent::SessionReady { id, loaded: true }` plus parsed `SessionConfig` (no history replay).
   - `AdapterCommand::LoadSession { external_session_id }` (`adapter.rs:51-53` carries no `native_root`) -> derives `cwd` from `self.workspace_root` (via `sage_core::win32_path::simplified`) without changing `AdapterCommand::LoadSession`, and sends `session/load` with the same params.
     - During `PendingRequest::LoadSession`, incoming `session/update` replay chunks are absorbed when Sage already holds durable SQLite history for that session, OR projected into imported history (`029_imported_session_history.sql`) when importing an external session started outside Sage.
3. **Path Normalization & `session/list` Client-Side Filtering (`runtime/ingress/path_norm.rs`)**:
   - Live probe (#7, #10) confirmed two critical `agy acp` `session/list` behaviors on Windows:
     1. `session/list` returns mixed path spellings (`"D:\\Sage"` alongside `"/d%3A/Sage"`).
     2. `session/list` returns sessions from **other** workspaces even when `params.cwd` is supplied (observed 58 sessions across unrelated cwds).
   - `normalize_acp_path(raw: &str) -> Option<PathBuf>`:
     1. Reject NUL, control characters, and paths > `PATH_BYTES_MAX`.
     2. Strip `file://` scheme if present.
     3. Percent-decode ASCII drive-colon escapes (`%3A`/`%3a`) and convert slash-prefixed Windows drive paths (`/d:/Sage` -> `D:\Sage`).
     4. Strip Windows verbatim prefix `\\?\` when followed by `<drive>:\`.
     5. Canonicalize if existing, or normalize separators & uppercase Windows drive letter for case-insensitive comparison.
   - `session/list` ingestion MUST apply **client-side filtering** against normalized `self.workspace_root` (plus any admitted `additionalDirectories` roots) and enforce a hard cap of `MAX_LISTED_SESSIONS = 200` (never trusting server-side `cwd` filtering alone). Raw native paths are never emitted to WebView or SQLite payloads.

### 4.3 Dynamic `configOptions` & `modes` (`runtime/config.rs`)

1. **Bounded Descriptors**:
   - Parse `result.modes`, `result.models`, and `result.configOptions` from `session/new`, `session/load`, and `session/resume`.
   - Enforce hard bounds before constructing `SessionConfig`:
     - Max `16` config options (`MAX_STANDARD_ACP_CONFIG_OPTIONS = 16`).
     - Max `64` choices per select option (`MAX_STANDARD_ACP_CHOICES = 64`).
     - Max `256` chars for option/choice labels (sanitized via `normalized_label_text`).
   - Deduplicate `modes` against `configOptions` entries with `category == "mode"` (keeping `SessionConfig.modes` and the `mode` option synchronized via `SessionConfig::set_current_mode`, `crates/sage-acp-protocol/src/session_config/mod.rs:248-260`).
   - Map `models.availableModels` into a synthetic `category: "model"` option only if `configOptions` did not already advertise a `model` option; populate `SessionConfig.confirmed_model` and `SessionConfig.confirmed_effort` (from `category == "thought_level"`).
   - Update `CapabilitySnapshotV1.model_count` and `config_count` from negotiated `SessionConfig` (bounded `<= 128` / `<= 16`).
2. **Mutations, Dynamic Morphing & Config Channel Publishing**:
   - Implement `HarnessAdapter::session_config()`, `config_pending()`, `config_hydrating()`, and `configure(&ConfigIntent)`:
     - `ConfigMutation::Mode { mode_id }` -> sends `session/set_mode { sessionId, modeId }` (or `session/set_config_option` if `mode` is only in `configOptions`). Validates against `access_policy::governs_session_modes`. On `{}` response, updates `current_mode_id` (and also handles the subsequent `current_mode_update` + `config_option_update` notifications idempotently).
     - `ConfigMutation::Option { config_id, value }` -> validates against `SessionConfig::validate_value`, strips `"Default"` sentinel (never sends raw `"Default"` on the wire), and sends:
       ```json
       {"jsonrpc":"2.0","id":N,"method":"session/set_config_option","params":{"sessionId":"<ext>","configId":"thought_level","value":"high"}}
       ```
     - **Response `result.configOptions` & dynamic `thought_level` removal**: Parse `result.configOptions` directly from the `session/set_config_option` JSON-RPC response (verified live on `agy acp v1.5.19`) as well as from `config_option_update` notifications. Whenever updated `configOptions` omits `category: "thought_level"` (e.g., switching to `gemini-pro-orchestrator`), clear `SessionConfig.confirmed_effort = None` immediately.
   - **How config updates reach the WebView (zero nonexistent event variants)**:
     - `SessionScopedEvent` (`crates/sage-acp-protocol/src/intent/session_event.rs:107-121`) has `Notice`, `Title`, `TurnModel`, `Activity`, `Chrome` (there is no `ConfigChanged` variant).
     - Sage propagates `SessionConfig` changes via `NativeRuntime::publish_config()` (`src-tauri/src/acp/bindings/runtime/state.rs:6-18`), which reads `self.0.session_config()` and `self.0.config_hydrating()` into `ConfigChannel::update` (`src-tauri/src/acp/session_config/channel.rs:106-158`).
     - Therefore, on `config_option_update` and `current_mode_update`: mutate `StandardAcpRuntime`'s internal `SessionConfig` state, clear `config_hydrating`, and return `AdapterEvent::Absorbed` (plus `AdapterEvent::Session { id, event: SessionScopedEvent::TurnModel(..) }` only if the effective model changed). `NativeRuntime::publish_config()` publishes the updated config to the WebView automatically.
     - Remove `current_mode_update` and `config_option_update` from `STANDARD_UNMAPPED_UPDATES` in `surface.rs` so they are never emitted as `Unsupported` items.
3. **Lazy Advertisement Tolerance**:
   - If `session/new` returns empty `configOptions`, set `config_hydrating = true` until the first `config_option_update` or turn start.
   - When restoring persisted choices from `acp_session_config_choices`, skip any stored option ID/value not offered by the live session rather than failing session activation (preserving the stored choice in `SessionConfig.unreported` while hydrating).
4. **Honest Access Mode Integration (`runtime/turn.rs`, `ingress/permission.rs`, `ingress/safety.rs`)**:
   - When `profile.mode_governed_access == true`:
     - `prompt_with_mode` looks up `target_mode = access_policy::session_mode(binding_id, access_mode)`. If the live session does not advertise `target_mode`, return `AdapterRuntimeError::UnsupportedCommand` (never approximate).
     - If `current_mode_id != Some(target_mode)`, send `session/set_mode` first and hold `DeferredPrompt`.
     - In `ingress/permission.rs`: any `session/request_permission` received under `Ask`, `AcceptEdits`, `Plan`, or `Auto` surfaces to the user (`PermissionReply::AwaitUser`). Only `ReadOnly` auto-denies.
     - In `ingress/safety.rs`: for mode-governed harnesses operating in `AcceptEdits` (file edit tools) or `Auto` (tools natively permitted by the harness's sandbox/mode), do **not** falsely trip `unexpected_completion`. Continue enforcing strict `unexpected_completion` kill-switches for `ReadOnly`, `Plan` (any edit/execute tool), `Ask` (any non-read tool without written approval), and non-mode-governed `WorkspaceWrite`.

### 4.4 `available_commands_update` Slash Commands & Skills

1. **Dynamic Capability Derivation (`HarnessAdapter::catalog_capabilities`)**:
   - `StandardAcpRuntime` already ingests `available_commands_update` into `ActiveSession.commands` (capped at 512 commands / 256 KiB in `surface/command_list.rs`).
   - Implement `HarnessAdapter::catalog_capabilities(&self)` on `StandardAcpRuntime`:
     - Clone base `self.capabilities` and derive:
       - `native_session_compact = commands.has("compact")`
       - `goal.set = commands.has("goal")` (command-backed goal admission via `prepare_goal_command`, `adapter/model.rs:284`)
     - Automatically surfaces `/compact` and `/goal` UI affordances for `agy acp` (and any other ACP agent advertising them) via existing migration `035_catalog_capabilities.sql` with **zero harness-name checks**.
   - All 15+ advertised `agy acp` commands (`/plan`, `/compact`, `/goal`, `/swarm`, `/schedule`, `/browser`, `/grill-me`, `/teamwork`, `/learn`, `/boost`, `/run-workflow`, plus user/workspace/plugin skills) appear automatically in `ComposerSlashMenu.tsx`.
2. **Prompt-Start Leading `/` Context Suppression**:
   - In extracted `src-tauri/src/acp/attached_context_render.rs` (`effective_prompt`) and `standard_acp/runtime/turn.rs`:
     - Detect `is_leading_slash_command = prompt.as_str().trim_start().starts_with('/') && prompt.command_revision.is_some()` (or matching an advertised command name).
     - Preserve the raw `/command ...` verbatim as the first `{"type":"text","text":"/..."}` block without prepending injected workbench headers that break CLI slash command parsing; attached files and images travel as subsequent standard ACP `resource` / `image` content blocks (supported by `agy acp` `v1.5.15+`).
     - Leading `/` commands are always **queued** when a turn is active, never steered mid-turn.

### 4.5 `elicitation/create` Across Standard ACP (`elicitation.rs` & `elicitation_form.rs`)

1. **Protocol-Wide Enablement**:
   - `handshake.rs` and `runtime/elicitation.rs` gate `elicitation: { form: {}, url: {} }` purely on `profile.elicitation` (enabled for Antigravity and Custom ACP, and ready for OpenCode once characterised).
2. **Generic `qN` / `qN_other` Companion-Field Folding (`src-tauri/src/acp/elicitation_form.rs`)**:
   - `agy acp`'s `ask_question` emits JSON Schema properties with lexical companion keys (e.g., `q0` enum/oneOf + optional `q0_other` string field for free-text "Other" input), without Claude's vendor `_meta._askUserQuestionCustomAnswer` marker.
   - Extend `form_request()` generically (no harness-name check):
     - A property `<base>_other` (type `"string"`, optional, no enum/oneOf, no `minLength`/`maxLength`/`pattern`/`format`) whose `<base>` exists in `properties` as a choice question (`options.is_some()`) is folded identically to `companion_of`: sets `question.allows_other = true` and `question.other_answer_id = Some("<base>_other")`.
     - Preserve property order so paged multi-question cards in `UserInputPrompt.tsx` stay stable.
3. **Forwarded Subagent & Workflow Prompts (`v1.5.16+`)**:
   - Raise `MAX_ELICITATIONS` in `runtime/elicitation.rs` from `4` to `8` (matching `permissions` cap) and ensure concurrent pending elicitations from parallel subagents remain independently addressable by scoped `SageServerRequestId`, never evicted while `reply == Reply::Pending`.

### 4.6 Safe `fs/read_text_file` Handler (`runtime/ingress/client_fs_read.rs`)

Currently `client_fs.rs:29-30` unconditionally refuses `fs/read_text_file` with `-32000` even when `clientCapabilities.fs.readTextFile: true` is advertised.

**New Bounded Implementation**:
- Request shape (ACP v1): `params: { sessionId: string, path: string, line?: number (1-based), limit?: number }`. Reject unexpected types or extra unknown keys with `-32602`.
- Preconditions (fail closed with `-32000` if any fail):
  1. `self.active` exists, `active.external_id == sessionId`, `!self.close_pending`, `!self.safety_alerted`.
  2. Normalize `path` via `path_norm::normalize_acp_path` and verify canonical containment inside `self.workspace_root` **or** an admitted `additionalDirectories` root via `path_inside` (rejects UNC paths, `..`, trailing Windows dots/spaces, symlinks/NTFS reparse points on any ancestor or leaf, non-regular files, and multi-hardlink targets).
  3. Read at most `MAX_CLIENT_READ_BYTES = 512 * 1024` bytes (plus 1 sentinel byte to detect overflow). If file exceeds 512 KiB and no bounded `line`/`limit` slice fits within 512 KiB, refuse with `-32000`.
  4. Validate UTF-8 (reject binary files cleanly with `-32000`).
  5. If `line` (1-based, >= 1) and/or `limit` (>= 1, capped at `10_000` lines) are supplied, slice lines accurately; otherwise return full text.
- Response: `{"jsonrpc":"2.0","id":wire_id,"result":{"content":"<utf8 text>"}}` via `EgressToken::client_fs_response()`.
- Read-only operations are permitted across all `SessionAccessMode`s (including `ReadOnly` and `Plan`).

### 4.7 Mid-Turn Steering, `session/cancel` Early-Stop Gating, Terminal Cleanup & Streaming Coalescing

1. **Mid-Turn Steering (`runtime/steer.rs`)**:
   - Advertise `CapabilitySnapshotV1.active_turn_steer` for ACP v1+ runtimes that accept a concurrent follow-up `session/prompt` during an active turn (characterised live in AGY-07 / AGY-10).
   - On `AdapterCommand::Steer { prompt, client_message_id }`:
     - Reject if no turn is active, `close_pending`, `safety_alerted`, or prompt starts with `/` (slash commands queue, never steer).
     - Send `session/prompt` tracked strictly as `PendingRequest::Steer { request_id }`.
     - **Non-terminal response guard**: A `PendingRequest::Steer` response **must never emit `TurnTerminal`** and **must never close** the primary turn's open items; only the primary `PendingRequest::Prompt` response terminates the turn.
     - Emit `AdapterEvent::SteerResponse { request_id, accepted: true }` on acceptance (or `accepted: false` on JSON-RPC error without failing the running turn).
     - **Live characterisation requirement (AGY-07 / AGY-10)**: Verify against live `agy acp v1.5.19` whether a steering `session/prompt` resolves immediately upon injection or settles when the running turn completes, so `SteerResponse` acceptance timing does not block or falsely time out.
     - Sage's `runtime/adapter_pump/steer.rs` journals `UserPrompt { text }` inline; `StandardAcpTranslator` absorbs echoed `user_message_chunk` per `docs/harness-render-contract.md:67`.
2. **`session/cancel` Early-Stop Gating**:
   - Implement `HarnessAdapter::defer_cancel(&mut self) -> bool` on `StandardAcpRuntime`:
     - If a pre-prompt `SetMode` or `SetConfig` request is in flight (`self.pending_prompt.is_some()`), mark `deferred.cancelled = true` and return `true` so cancel settles cleanly without racing an unstarted turn.
     - If `session/prompt` was queued but egress has not yet completed (`DeliveryState::Writing`), hold cancel until egress resolves, then dispatch `session/cancel`.
3. **Terminal Cleanup**:
   - On any terminal prompt result (`Completed`, `Cancelled`, `Failed`) or transport teardown:
     - Flush coalescer first, then `StandardAcpTranslator::close_open_items` closes open `ThoughtSummary`, `Text`, and `PlanEntries` items before emitting `TurnTerminal`.
     - Any still-pending `PermissionIntent` or `ElicitationIntent` bound to the ending turn is transitioned/cancelled cleanly (emitting `cancel` reply if the harness is still alive, and letting `store/terminalize.rs` sweep open tools to `Cancelled`).
4. **Streaming Delta Coalescing (`translator/coalesce.rs`)**:
   - Buffer consecutive `agent_message_chunk` / `agent_thought_chunk` cumulative snapshots per `(turn_id, item_id)` with a bounded `50ms` flush cadence (`STREAM_COALESCE_MS = 50`).
   - **Cumulative snapshot invariant**: Every flush (whether from `ingest` or `poll_request_deadlines()`) emits the **complete cumulative snapshot** of the item so far (never raw deltas), complying strictly with `docs/harness-render-contract.md:37`.
   - **Immediate flush triggers**:
     - First chunk of a new item (`ItemLifecycle::Started` -> instant UI feedback).
     - Switching between `agent_thought_chunk` and `agent_message_chunk`, or arrival of any `tool_call`, `plan`, `permission`, `elicitation`, or `prompt_response` terminal frame.
     - Buffer growth exceeding `16 KiB` since last flush.
   - **Crash / unexpected EOF drain**: `StandardAcpRuntime::unfinished_replies()` (`adapter/model.rs:365`) MUST drain any un-flushed buffered text/thought snapshot from `coalesce.rs` before closing open replies so trailing output is never lost on harness crash or pipe EOF.
   - Integrates with `HarnessAdapter::next_request_deadline()` / `poll_request_deadlines()` (`adapter/model.rs:178-186`) — zero extra background threads or timers.

### 4.8 Usage, Context Window, Turn Token Accounting, Account Quotas & Rate Limits

1. **Context Window (`usage_update`)**:
   - Ensure `usage_update` `size` (observed live from `agy acp`: `{ "used": 0, "size": 1048576 }`) populates `NormalizedPayload::Usage { context_window: Some(1_048_576), .. }` consistently.
2. **Per-Turn Token Accounting (`translator/usage.rs`)**:
   - On `session/prompt` result, parse optional `result.usage` (`inputTokens`, `outputTokens`, `cachedReadTokens`, `cachedWriteTokens`, `thoughtTokens`, `totalTokens`, `costUsd`).
   - **Gemini / ACP `cachedReadTokens` Normalization**:
     - Clamp subsets cleanly (`effective_input = input_tokens.max(cached_read_tokens)` when additive, `cache_read_tokens = cached_read_tokens.min(effective_input)`) so invariants (`cache_read_tokens <= input_tokens`, zero underflow) hold strictly before emitting `AdapterEvent::TurnSpend`.
   - `AdapterEvent::TurnSpend` flows directly into Sage's existing `ProviderUsageStore` (`provider_turn_spend` table in `crates/sage-db/src/provider_usage/queries.rs`).
3. **Normalized Rate-Limit / Quota Failure Class**:
   - **Live banner (already built into Sage)**: Emit `AdapterEvent::Session { id, event: SessionScopedEvent::Notice(SessionNotice { usage_limit: Some(UsageLimitNotice { .. }), .. }) }` (`crates/sage-acp-protocol/src/intent/session_event.rs:45-65`), which renders directly through `SessionNoticeStripUsageBanner.tsx` with zero new UI plumbing.
   - **Durable terminal reason**: Add `TurnTerminalReason::UsageLimit` to `crates/sage-acp-protocol/src/lifecycle.rs` and optional `resets_at_ms: Option<i64>` on `TurnTerminalOutcome` (persisted via migration `036_turn_usage_limit_reset.sql` rebuilding `acp_turn_terminal_reasons` — see §4.10).
   - In `standard_acp/translator/usage.rs`, classify JSON-RPC prompt errors carrying HTTP `429`, `RESOURCE_EXHAUSTED`, `quota_exceeded`, `rate_limit`, or `usage_limit` (parsing optional ISO-8601 / Unix `resetAt` / `retryAfter` from `error.data`) into both `UsageLimitNotice` and `TurnTerminalReason::UsageLimit`.
4. **Account Quota Windows, Plan & Credits (`antigravity_probe.rs` -> `UsageCell` -> `ProviderUsageStore`)**:
   - `BindingRecord::probe_usage()` / `known_probed_usage()` already exist in `registry/record.rs:146-164` and `HarnessCatalog::probe_usage()` (`harnesses/model_options.rs:38-57`).
   - `antigravity_probe.rs` runs `agy -p "/usage" --output-format json` and `agy -p "/credits" --output-format json` (both verified `num_turns: 0`, zero LLM calls, bounded 10s / 64 KiB):
     - **Plan label**: Leave `UsageSnapshot.plan = None` in `antigravity_probe.rs` unless `agy -p "/usage" --output-format json` adds a dedicated plan/tier field upstream (`command.data.description` is a generic quota-explanation paragraph, not a tier name; zero `_meta.antigravity` key lookups inside generic `StandardAcpRuntime`).
     - **Epoch-0 sentinel guard**: Live `agy -p "/usage" --output-format json` returns `"reset_time": "1970-01-01T00:00:00Z"` for unused buckets (`remaining_fraction: 1`). Convert RFC3339 using `resets_at = (unix_secs > 0).then_some(unix_secs)` so unused buckets never render bogus 1970 timestamps.
     - **Disambiguated bucket labels**: Live `/usage` reuses identical bucket names (`Weekly Limit Remaining`, `Five Hour Limit Remaining`) across groups (`Gemini Models` and `Claude and GPT models`). Combine group + window into distinct labels (`"Gemini 5h"`, `"Gemini Weekly"`, `"Claude/GPT 5h"`, `"Claude/GPT Weekly"`), mapping `"5h"` -> `300` min and `"weekly"` -> `10_080` min, `used_percent = ((1.0 - remaining_fraction.clamp(0.0, 1.0)) * 100.0).round() as i64`, capped at `MAX_USAGE_WINDOWS = 8`.
     - **Credits**: Map `command.data.remaining_credits` (from `/credits`) into optional `UsageSnapshot.remaining_credits: Option<f64>` (persisted in `harness_quota_snapshots` sidecar DB via an idempotent column migration matching `migrate_quota_window_labels`).
   - `StandardAcpRuntime` implements `HarnessAdapter::usage(&self) -> Option<Arc<UsageCell>>`, exposing the binding's `UsageCell` to `ComposerUsageLimits.tsx` identically to Claude Code and Codex.

### 4.9 MCP Server Passthrough, Sage Artifact Tools & `additionalDirectories`

1. **HTTP/SSE MCP Transport (`src-tauri/src/acp/mcp.rs` + `mcp/http.rs`)**:
   - Extend `McpServerDescriptor` with `Http { name, url, headers }` and `Sse { name, url, headers }`:
     - Validate URL scheme (`https://` or loopback `http://127.0.0.1` / `http://[::1]`; reject credentials in URL and control characters).
     - Cap headers (`MAX_HEADERS = 16`), redact header values in `Debug` / diagnostics just like `McpEnv`.
     - Serialize to ACP `session/new` `mcpServers` wire format: `{"type":"http"|"sse","name":...,"url":...,"headers":[{"name":...,"value":...}]}`.
   - Add `McpAdmission::has_http_or_sse(&self) -> bool`. When true and `profile.http_mcp_arg` is `Some("--process-per-session")`, `AcpLaunchAuthority` appends `--process-per-session` automatically (required by `agy acp` per `docs/ide/extensions/acp.md`).
   - **Never forward arbitrary user-configured MCP servers via `session/new` `mcpServers` to Antigravity (`antigravity-cli#1530`)**: In `agy acp` (`v1.4.12`–`v1.5.22`), servers loaded from `~/.gemini/config/mcp_config.json` / `.agents/mcp_config.json` are lazy-loaded by default, whereas servers passed via ACP `session/new` `mcpServers` force `ForceAllToolsEager = true` into a shared 20,000-token (~53 KB) eager customization budget (pooled with skills/workflows/subagents). Overflow evicts the largest eager tools silently instead of demoting them to lazy. Keep `session/new` `mcpServers` strictly bounded to Sage's compact built-in `sage-browser` server (guarded by schema byte-budget unit tests) and let `agy` load user MCP servers lazily from config.
2. **Sage Local Artifact MCP Tools (`sage_create_artifact`, etc.)**:
   - **Windows (already wired!)**: `src-tauri/src/acp/service/browser_mcp.rs:135-143` and `src-tauri/src/acp/browser/mcp.rs:196-197,246` **already** serve `sage_create_artifact`, `sage_update_artifact`, `sage_read_artifact`, and `sage_list_artifacts` inside `McpServerDescriptor::BrowserStdio` (`"sage-browser"`), which is already passed into `StandardAcpRuntimeFactory::with_mcp` -> `session/new` `mcpServers`. Do **not** create a duplicate `sage-artifacts` stdio server on Windows; verify in AGY-09/AGY-10 that `agy acp` discovers and invokes those tools cleanly through `"sage-browser"`.
   - **Non-Windows (`#[cfg(not(windows))]`)**: Because `acp::browser` is WebView2-only on Windows, AGY-09 optionally adds a minimal `#[cfg(not(windows))]` stdio artifact MCP descriptor backed by `ArtifactCapability` so macOS/Linux Standard ACP sessions retain identical artifact authoring parity.
3. **Multi-Root Workspaces (`additionalDirectories`)**:
   - Currently `src-tauri/src/acp/bindings/registry/record_root.rs:41-54` enforces `single_root_authority` (`let [root] = roots.as_slice()`) and `BindingProjectRoot::StandardAcp` holds a single `ProjectRootAuthority`.
   - Single-root projects work immediately across M1–M2 without changing `RootPolicy::StandardAcp`.
   - In **AGY-09**, extend `BindingProjectRoot::StandardAcp` to hold `{ primary: ProjectRootAuthority, additional: Vec<ProjectRootAuthority> }` (bounded `MAX_ADDITIONAL_DIRS = 8`, validated identically via `ProjectRootAuthority`), update `RootPolicy::StandardAcp` in `record_root.rs` to admit 1..=9 roots (primary + up to 8 additional), register all admitted roots in `ResourceMapper` and `client_fs_read.rs`, and pass secondary canonical roots in `session/new` / `session/load` / `session/resume` `params.additionalDirectories` (plus `--add-dir` at launch when `profile.add_dir_arg` is set) whenever `supports_additional_directories` is true.

### 4.10 SQLite Schema & Migration Summary

Existing core migrations (`001_initial.sql` .. `035_catalog_capabilities.sql`) already provide `agent_sessions`, `acp_session_config_choices`, `acp_turn_usage_snapshots`, `acp_turn_terminal_reasons` (`011_turn_usage_snapshots.sql`), `acp_child_thread_bindings`, `acp_child_thread_transcripts`, `acp_session_surfaces`, `session_facts`, `029_imported_session_history.sql`, `030_session_capabilities.sql`, and `035_catalog_capabilities.sql`.

Only **two minimal, additive schema updates** are needed across the entire spec (both in M3 / AGY-08; zero schema changes in M1 or M2):

1. **Core DB Migration `src-tauri/migrations/036_turn_usage_limit_reset.sql`** (registered in `src-tauri/src/acp/migration/`):
   - Because `acp_turn_terminal_reasons` (`011_turn_usage_snapshots.sql:19-32`) is a `STRICT` table with `CHECK (kind IN ('authRequired','harnessExited','protocolError','cancelledByUser','refusedVersion','timeout','other'))`, migration `036` **rebuilds `acp_turn_terminal_reasons`** inside a transaction to:
     - Expand `CHECK (kind IN ('authRequired','harnessExited','protocolError','cancelledByUser','refusedVersion','timeout','usageLimit','other'))`.
     - Add nullable `resets_at_ms INTEGER` column.
     - Copy all existing rows verbatim and swap the table atomically.
   - Update `src-tauri/src/acp/store/terminal_reason.rs`, `src-tauri/src/acp/projection.rs`, and `src/domain/acp.ts` to decode `'usageLimit'` and `resetsAtMs`.
2. **Sidecar `ProviderUsageStore` (`crates/sage-db/src/provider_usage/queries.rs`)**:
   - Add idempotent `migrate_quota_credits(connection)` (mirroring `migrate_quota_window_labels`) adding nullable `remaining_credits REAL` to `harness_quota_snapshots`.

### 4.11 Known `agy acp` Limits & Graceful Degradation

| Known `agy acp` Limitation | Honest Sage Behavior |
| --- | --- |
| `session/fork` not advertised | `CapabilitySnapshotV1.rewind = RewindCapability::latest_fork(false)`; Composer/Transcript Undo & Fork actions remain hidden cleanly. |
| `promptCapabilities.audio == false` | Audio prompt blocks are refused before dispatch; offline Parakeet voice dictation continues transcribing to text in Sage's Composer as usual. |
| `terminal: false` (client terminal not used) | `agy` runs commands inside its own subprocess/sandbox; Sage projects `ToolCategory::Execute` cards with streamed output and exit codes. |
| `write_text_file: false` on `antigravity-acp` | `agy` writes workspace files natively under its active mode/sandbox and streams inline diffs; avoids `client_fs.rs` single-use permission conflicts in `accept-edits`/`auto`. |
| `auto` mode absent without OS sandbox or on business accounts | `AccessModeCapability` (`session_mode_id: Some("auto")`) is omitted dynamically when absent from live `modes`/`configOptions`; falls back to `Ask` (`"default"`). |
| `thought_level` morphs or disappears per model | `runtime/config.rs` parses `result.configOptions` from `session/set_config_option`, clears `confirmed_effort` when absent, and always sends `model` before `thought_level`. |
| Mixed Windows / URI-encoded paths & cross-workspace rows in `session/list` | Normalized transparently in `path_norm.rs` and client-side filtered to active project roots (cap 200). |
| No dedicated Swarm board ACP notifications yet | Phase 1 uses standard tool calls + forwarded elicitations + `sage_create_artifact` (via `sage-browser` on Windows); Phase 2 adds capability-gated generic Multi-Agent Board surface (§5.2). |

---

## 5. Swarm (`/swarm`) & Rich Auxiliary UI Surfaces

### 5.1 Phase 1: Immediate `/swarm` Execution (Zero Custom Protocol)

Works out-of-the-box upon completing M1–M3 with **zero custom ACP extensions and zero new UI surfaces**:

1. **Discovery & Invocation**: `agy acp` advertises `swarm` in `available_commands_update`. Typing `/swarm <goal>` in Sage's Composer dispatches cleanly via leading-`/` context suppression (§4.4).
2. **Coordinator Execution & Subagent Forwarding**:
   - Coordinator tool calls (`swarm`, `post_message`, `read_board`, `swarm_wait`) stream as standard `ToolCall` / `PlanEntries` items (and map structurally to `NormalizedPayload::Collaboration` when subagent tool metadata is present, rendering via Sage's existing `CollaborationItem.tsx`, `SubagentSurface.tsx`, and `SessionSurfacePanel.tsx`).
   - Because `agy acp` v1.5.15+ keeps the turn open until non-daemon swarm tasks settle, and v1.5.16+ forwards subagent permission requests and `ask_question` elicitations onto the parent session stream, users can approve worker actions and answer worker questions natively in Sage's `PermissionPrompt.tsx` and `UserInputPrompt.tsx`.
3. **Rich Swarm Artifacts via `sage_create_artifact`**:
   - Through Sage's existing `sage-browser` MCP server on Windows (and optional non-Windows artifact stdio bridge in AGY-09), the swarm coordinator can call `sage_create_artifact` (`kind: "markdown" | "diagram" | "html"`) to publish an interactive Swarm Overview, dependency graph (Mermaid), or status dashboard directly into Sage's right pane (`ArtifactSurface.tsx` / `ArtifactHtmlView.tsx`), persisted in `ArtifactStore` with full version history and annotation support.

### 5.2 Phase 2: Optional Interactive Multi-Agent Board Auxiliary Surface (Invariant-Safe Design)

If users want a live, structured **Swarm Overview / Board** view in Sage's right pane (showing Goal, Threads, Roster with member states/models, live Board feed, and Screenshot timeline) without asking the coordinator to manually regenerate HTML artifacts, Sage implements it as a **generic, protocol-capability-gated auxiliary surface** — with **zero `"antigravity"` checks in the WebView**.

#### Capability & Normalized Contract
- Add `#[serde(skip_serializing_if = "is_false")] pub multi_agent_board: bool` to `CapabilitySnapshotV1` (default `false`), mirrored in `src/domain/acp.ts` (`AcpCapabilitySet`) and `FROZEN_ACP_TRANSPORT_FIELDS` in `scripts/acp-transport-parity.mjs`.
- Define bounded domain DTO `MultiAgentBoardSnapshotV1` in `crates/sage-acp-protocol/src/board.rs` (<= 200 lines):
  - `title: SafeText<256>`
  - `goal: Option<{ title: SafeText<256>, summary: SafeText<1024> }>`
  - `threads: BoundedVec<BoardThread, 32>` (`id`, `title`, `goal`, `member_names`)
  - `members: BoundedVec<BoardMember, 32>` (`name`, `role`, `state: Working | Waiting | Stopped | Killed`, `model: Option<SafeText<128>>`, `workspace_mode: Option<SafeText<32>>`, `task_summary: Option<SafeText<512>>`)
  - `posts: BoundedVec<BoardPost, 200>` (`seq: u64`, `agent: SafeText<64>`, `text: SafeText<4096>`, `timestamp: SafeText<64>`, `screenshots: BoundedVec<SafeResourceLocation, 4>`) — bounded tail window, max 256 KiB total serialized snapshot.

#### Two Strictly Bounded Rust Producer Paths (Priority Order)
1. **Primary (Protocol-Native — Preferred)**: When `agy acp` (or any other ACP harness) advertises a standard/extension board notification capability in `initialize`, `StandardAcpRuntime` ingests bounded board updates directly over stdio JSON-RPC.
2. **Secondary (Opt-In Curated Board Reader — Strictly Documented JSON/JSONL Only)**:
   - Behind a generic Rust `trait MultiAgentBoardSource: Send + Sync` owned by the binding registration (never scraping private protobufs or undocumented binary stores, rejecting T3 Code anti-pattern #3).
   - Reads **only** the documented text board directory `~/.gemini/antigravity-cli/brain/<sessionId>/.system_generated/swarm/` (respecting `--gemini-dir` / `--app-data-dir` if configured): `swarm.json`, `members.json`, `plan.json`, and tail of `board.jsonl`.
   - **Deterministic `members.json` state derivation** (verified against live `agy` schema `{ killed, phase, wake_mode, desired_state, applied_model, model }`):
     - `killed == true` -> `Killed`
     - `phase != "RUNNING"` -> `Stopped`
     - `wake_mode == "working"` -> `Working`
     - otherwise -> `Waiting`
     - Join `plan.json`'s `tasks[member_name]` for `task_summary`, and use `applied_model.or(model)` for `model`.
   - Hard security & resource bounds:
     - `symlink_metadata` / reparse-point rejection on every path segment.
     - Hard read caps (`256 KiB` per JSON file, `1 MiB` tail seek on `board.jsonl`, max `200` parsed entries).
     - Path sanitization: any `Screenshot: <path>` reference is mapped through `ResourceMapper` (if inside workspace) or admitted through `sage-images/src/admit.rs` (bounded <= 256 KiB PNG/JPEG/WEBP) — raw native paths are **never** sent to the WebView.
     - Watch/poll loop runs **only** while the user has the right-pane Board view open for an active chat; immediately suspends on tab switch, pane close, or chat sleep (`idleCpuSingleCorePercent <= 0.5%`).

#### Right-Pane UI & Bundle Budget Compliance
- Add generic `AgentPaneViewKind::multiAgentBoard` to `src/workbench/agentPaneViews.ts` and `AgentPaneViewCanvas.tsx`.
- **Bundle budget accounting**:
  - `AgentPaneViewCanvas.tsx` is bundled into `AgentResourcesPopover.tsx` (`docs/performance/budgets.json:184-187`: cap `3,680 B`, measured `3,461 B` — only `219 B` headroom). Keep the `AgentPaneViewCanvas.tsx` addition to a single minimal `lazyParts` branch (< 80 B gzip) so `AgentResourcesPopover.tsx` stays within its cap.
  - Put all board rendering inside lazy-loaded `src/workbench/MultiAgentBoardSurface.tsx` with its own `lazyFeatureChunks` cap in `docs/performance/budgets.json` (target `<= 3,500 B` gzip JS / `<= 900 B` CSS; **0 B** added to `initial` or `agentOneChat`), and verify total emitted JS stays under `webTotalJsGzipBytes` (`461,200 B` cap, `budgets.json:14`).
- Pure React rendering with zero `dangerouslySetInnerHTML` and zero CSP changes; unmounts completely when inactive.
- Optional "Post to board" message input routes back through Sage's normal chat prompt/steer pipeline (no backdoor local HTTP/Connect `ConversationService` calls).

### 5.3 Future Extensibility Boundary: MCP Apps (`ui://`)

- Verified in #7: `agy acp` currently exposes MCP servers as plain-text tools and does **not** mount `ui://` MCP App iframes (Antigravity App-only).
- If Sage later adds MCP Apps (`io.modelcontextprotocol/ui`) across harnesses:
  - Gate via `CapabilitySnapshotV1.mcp_apps: bool` (with matching updates to `src/domain/acp.ts` and `scripts/acp-transport-parity.mjs`) + Rust-mediated `read_mcp_resource` IPC.
  - Render `ui://` HTML strictly inside an isolated iframe matching `ArtifactHtmlView.tsx` (`sandbox="allow-scripts"`, `default-src 'none'`, main WebView CSP unchanged).
  - Any iframe-to-host action (`callTool`, thread post, external link) MUST cross a typed, bounded `postMessage` bridge in Rust/WebView with explicit user confirmation before any mutating tool call (adopting T3 Code's `McpAppFrame` confirmation invariant).

---

## 6. Phased Implementation Plan, Ticket Breakdown & Verification Strategy

### 6.1 Milestone Dependency Graph

```mermaid
flowchart LR
  M1["M1: Discovery, Admission, Launch & Auth"] --> M2["M2: Standard ACP Core Upgrades"]
  M2 --> M3["M3: Slash, Steer, Usage/Quota & MCP"]
  M3 --> M4["M4: Replay Fixtures, Parity & Live Gates"]
  M4 --> M5["M5 (Phase 2): Generic Multi-Agent Board UI"]
```

### 6.2 Sequenced Milestones & Ticket Breakdown

| Ticket | Milestone | Goal | Exact Files to Touch | Migration / Policy Impact | Labels |
| --- | --- | --- | --- | --- | --- |
| **AGY-01** | M1 | Curated domain, discovery & catalog metadata for `agy` | `crates/sage-domain/src/harness.rs`, `src-tauri/src/harness_discovery.rs`, `src-tauri/src/harness_discovery/{candidates.rs,validation.rs,parsing.rs}`, `src-tauri/src/harnesses/curated_entries.rs`, `src/domain/harness.ts`, `src/ui/PickerLogo.tsx` | None (0 B startup impact) | `status:ready` |
| **AGY-02** | M1 | `antigravity-acp` curated binding, `StandardAcpProfile` (`write_text_file: false`), registry + `record/admission.rs` extraction, characterisation & `access_policy` | `src-tauri/src/acp/bindings/standard_acp/{profile.rs,antigravity.rs,launch.rs,mod.rs}`, `src-tauri/src/acp/bindings/{registry.rs,characterisation.rs,access_policy.rs}`, `src-tauri/src/acp/bindings/registry/{record.rs,record/admission.rs,record_reason.rs,record/models.rs,standard_acp.rs}` | None (keeps `record.rs <= 400` lines) | `status:ready` |
| **AGY-03** | M1 | Bounded `agy models` pre-session probe & generic ACP `authMethods` (`auth.terminal: true`, `description` parsing, `authenticate_acp_harness` IPC + lazy picker) | `src-tauri/src/acp/bindings/standard_acp/{antigravity_probe.rs,handshake.rs,runtime/auth.rs}`, `src-tauri/src/commands/acp/standard_auth.rs`, `src-tauri/src/ipc_commands.rs`, `src/services/{acpDesktop.ts,acpDesktop.test.ts}`, `src/features/harness/{HarnessSignInStatus.tsx,AcpAuthMethodPicker.tsx}`, `docs/performance/budgets.json`, `scripts/check-policy.mjs` (`reviewedSpawnModules`) | Adds 1 reviewed spawn module + 1 lazy chunk cap | `status:ready`, `needs-real-app-test` |
| **AGY-04** | M2 | `session/load` (`self.workspace_root`), `session/resume`, `session/list` import with client-side normalized `cwd` filter (cap 200), capability ceiling update & `commands.rs` extraction | `src-tauri/src/acp/bindings/registry/standard_acp.rs`, `src-tauri/src/acp/bindings/standard_acp/{handshake.rs,runtime.rs}`, `src-tauri/src/acp/bindings/standard_acp/runtime/{commands.rs,permission_commands.rs,ingress.rs,session_ops.rs,title_read.rs}`, `src-tauri/src/acp/bindings/standard_acp/runtime/ingress/path_norm.rs` | None (keeps `ingress.rs` & `commands.rs <= 400` lines) | `status:ready` |
| **AGY-05** | M2 | Dynamic `configOptions` & `modes` (`NewSession { model: Some(_) }`, ordered `model` -> `thought_level`, `result.configOptions` morphing/removal, `NativeRuntime::publish_config()`, mode-governed access enforcement) | `src-tauri/src/acp/bindings/registry/standard_acp.rs`, `src-tauri/src/acp/bindings/standard_acp/{surface.rs,runtime.rs}`, `src-tauri/src/acp/bindings/standard_acp/runtime/{config.rs,commands.rs,ingress.rs,turn.rs}`, `src-tauri/src/acp/bindings/standard_acp/runtime/ingress/{permission.rs,safety.rs}` | None (reuses `acp_session_config_choices`) | `status:ready` |
| **AGY-06** | M2 | Protocol-wide `elicitation/create`, `qN`/`qN_other` folding, raised `MAX_ELICITATIONS = 8` & safe `fs/read_text_file` handler | `src-tauri/src/acp/elicitation_form.rs`, `src-tauri/src/acp/bindings/standard_acp/{handshake.rs,runtime/elicitation.rs}`, `src-tauri/src/acp/bindings/standard_acp/runtime/ingress/{client_fs.rs,client_fs_read.rs,path.rs}` | None | `status:ready` |
| **AGY-07** | M3 | `available_commands_update` -> `catalog_capabilities` (`/compact`, `/goal`), leading `/` context suppression (`attached_context_render.rs` extraction), mid-turn `Steer` (non-terminal guard), `defer_cancel` & 50ms coalescer w/ EOF drain | `src-tauri/src/acp/{attached_context.rs,attached_context_render.rs}`, `src-tauri/src/acp/bindings/registry/standard_acp.rs`, `src-tauri/src/acp/bindings/standard_acp/runtime/{commands.rs,turn.rs,steer.rs}`, `src-tauri/src/acp/bindings/standard_acp/{translator.rs,translator/coalesce.rs,translator/terminal.rs}` | None (reuses `035_catalog_capabilities.sql`; keeps `attached_context.rs` & `translator.rs <= 400` lines) | `status:ready` |
| **AGY-08** | M3 | `TurnSpend` (Gemini `cachedReadTokens` clamp), `UsageLimitNotice` + durable `TurnTerminalReason::UsageLimit` (`acp_turn_terminal_reasons` rebuild), `agy` `/usage` (epoch-0 & group-disambiguated labels) & `/credits` quota provider | `crates/sage-acp-protocol/src/{lifecycle.rs,usage.rs}`, `crates/sage-db/src/provider_usage/queries.rs`, `src-tauri/migrations/036_turn_usage_limit_reset.sql`, `src-tauri/src/acp/migration/`, `src-tauri/src/acp/{store/terminal_reason.rs,projection.rs}`, `src/domain/acp.ts`, `src-tauri/src/acp/bindings/standard_acp/{antigravity_probe.rs,translator/usage.rs,translator/terminal.rs,runtime/commands.rs}` | Core migration `036` (rebuilds `acp_turn_terminal_reasons` `CHECK`) + sidecar `remaining_credits` column | `status:ready` |
| **AGY-09** | M3 | HTTP/SSE MCP transport (`--process-per-session`), multi-root `RootPolicy::StandardAcp` + `additionalDirectories` (`--add-dir`), Windows `sage-browser` artifact tool verification + optional non-Windows artifact stdio bridge | `src-tauri/src/acp/{mcp.rs,mcp/http.rs}`, `src-tauri/src/acp/bindings/registry/record_root.rs`, `src-tauri/src/acp/bindings/standard_acp/{handshake.rs,launch.rs,runtime/launch.rs,runtime/ingress/client_fs_read.rs}` | None | `status:ready`, `needs-real-app-test` |
| **AGY-10** | M4 | Real `agy acp` NDJSON replay fixtures, barrier-gated concurrency/steer/cancel tests, render parity suite & live desktop verification | `src-tauri/tests/fixtures/harness-traces/antigravity/`, `src-tauri/src/acp/tests/render_parity.rs`, `src/features/chat/acp/harnessRenderParity.fixture.json`, `docs/harness-render-contract.md` | None | `status:ready`, `needs-real-app-test` |
| **AGY-11** | M5 (Phase 2) | Optional generic Multi-Agent Board auxiliary surface (Swarm Overview in right pane) | `crates/sage-acp-protocol/src/{intent/capability.rs,board.rs}`, `src-tauri/src/acp/bindings/standard_acp/board_reader.rs`, `src/domain/acp.ts`, `scripts/acp-transport-parity.mjs`, `src/workbench/{agentPaneViews.ts,AgentPaneViewCanvas.tsx,MultiAgentBoardSurface.tsx}`, `docs/performance/budgets.json` | Updates `FROZEN_ACP_TRANSPORT_FIELDS` + lazy chunk cap (within `AgentResourcesPopover` & `webTotalJsGzipBytes`) | `needs-owner`, `needs-real-app-test` |

### 6.3 Verification Strategy & Required Gates

1. **Automated Policy & Frontend Gates** (required on every PR touching frontend, policy, or protocol):
   ```powershell
   npm run check
   npm run test:web-bundle
   ```
   Verifies TypeScript, ESLint, Vitest (zero mocking of Sage's own modules; fake only native IPC edge), `scripts/check-policy.mjs` (`<= 400` lines, `reviewedSpawnModules`, CSP oracle, `acp-transport-parity.mjs`, forbidden deps/patterns), `scripts/package-resource-policy.mjs`, and `docs/performance/budgets.json`.

2. **Automated Rust Gates** (required on every PR touching `crates/` or `src-tauri/`):
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
   Includes:
   - **Deterministic NDJSON ACP Replay Fixtures** (`src-tauri/tests/fixtures/harness-traces/antigravity/`): Sanitized recordings from live `agy acp v1.5.19` with `<workspace>` placeholder materialization covering:
     1. `initialize` (`auth.terminal: true`, `write_text_file: false`) -> `session/new` -> `available_commands_update` + `usage_update` (`size: 1048576`) -> streaming thought/text -> tool call + `fs/read_text_file` + native file edit diff -> prompt `usage`;
     2. `-32000` multi-method `authMethods` (untyped `oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform` + `terminal-login`) -> `authenticate` -> `session/new`;
     3. `configOptions` (`model`, `thought_level`, `mode`) -> switching `model` to `gemini-4-carbon` (shrinking `thought_level`) and `gemini-pro-orchestrator` (removing `thought_level` -> `confirmed_effort = None`) -> `current_mode_update` + absent `auto` mode;
     4. `elicitation/create` with `q0`/`q0_other` multi-question form + concurrent forwarded subagent question;
     5. `session/load` & `session/resume` + `session/list` returning mixed `D:\Sage`, `/d%3A/Sage`, and foreign-workspace rows (verifying client-side `cwd` filtering + 200 cap);
     6. `usage_limit` 429 error with `resetAt` -> `UsageLimitNotice` banner + durable `acp_turn_terminal_reasons` `'usageLimit'` row;
     7. `session/cancel` early-stop, mid-turn `Steer` (verifying `PendingRequest::Steer` never emits `TurnTerminal`), and unexpected EOF/crash draining un-flushed `coalesce.rs` snapshots via `unfinished_replies()` — using deterministic channel barriers (zero sleeps, zero retries).
   - **Render Parity Suite**: Add `antigravity-acp` to `src-tauri/src/acp/tests/render_parity.rs` and update `src/features/chat/acp/harnessRenderParity.fixture.json` + `docs/harness-render-contract.md` coverage matrix.
   - **Security / Path-Containment Tests**: Verify `fs/read_text_file` rejects symlinks, NTFS reparse points, `..`, UNC paths, out-of-root paths, binary files, and >512 KiB reads; verify `path_norm.rs` never leaks raw native paths into `NormalizedPayload` or error text.

3. **Live Real-Backend & Desktop App Verification** (`AGENTS.md` mandatory rule — TypeScript simulator never counts):
   - Browser dev server against real Rust backend:
     ```powershell
     npm run dev -- --port 1420
     ```
     Open `http://127.0.0.1:1420/`, select **Antigravity** harness, verify model derivation, dynamic thinking effort (`thought_level` shrinking/hiding on orchestrator), mode switching (`Ask`, `Accept edits`, `Plan`, `Auto` when sandbox present), streaming thoughts/text/diffs, `/compact`, `/plan`, `/swarm`, `ask_question` elicitation cards, and `/usage` quota popover (with disambiguated Gemini vs Claude/GPT windows and no 1970 reset dates).
   - Full desktop app check (`needs-real-app-test` tickets AGY-03, AGY-09, AGY-10, AGY-11): Verify Windows Job Object process-tree cleanup on chat close/crash, `--process-per-session` with HTTP MCP, `sage_create_artifact` via `sage-browser` opening in right pane, OAuth/terminal sign-in flow, steering `session/prompt` resolution semantics, and `/swarm` worker peak process count against `windows_job_active_process_limit`.

### 6.4 Risk Register & Open Decisions for Owner Sign-Off

| ID | Risk / Open Question | Impact | Mitigation / Recommended Default |
| --- | --- | --- | --- |
| **R1** | **Windows Job Object process limit (`33`) during `/swarm`** | If a 4-worker `/swarm` concurrently launches shell commands + stdio MCP servers, exceeding 33 active processes in one Job Object could cause `CreateProcess` failures. | Measure peak process count in AGY-10 desktop test; if needed, make `TreeLimits` configurable per `StandardAcpProfile` (still bounded, e.g., `64`), never unbounded. |
| **R2** | **Pre-session model grouping (`agy models` flat slugs vs. `session/new` family + `thought_level`)** | `agy models` returns 20 effort-suffixed slugs (`gemini-4-neon-high`), whereas `session/new` `configOptions` splits `model` (8 base families) + `thought_level` (`low`/`medium`/`high`/`xhigh`/`max`, omitted on orchestrators). | **Recommended**: Group known `-{low,medium,high,xhigh,max}` suffixes in `antigravity_probe.rs` into base `ModelOption` entries with `effort_levels`, keep unsuffixed slugs verbatim, apply `model` before `thought_level` on session start, and reconcile to authoritative `session/new` `configOptions`. |
| **R3** | **Auth method UX when multiple untyped methods are offered** | `agy acp` advertises 4 untyped methods (`oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform`) plus `terminal-login`. Auto-picking one could log a user into the wrong account. | **Recommended**: Never auto-authenticate when >1 `AuthKind::Agent` method is advertised; parse `description` (max 200 chars) and surface generic lazy `AcpAuthMethodPicker.tsx` via `authenticate_acp_harness`. |
| **R4** | **Phase 2 Multi-Agent Board reader (`AGY-11`) scope** | Reading `agy`'s documented JSON/JSONL swarm board directory (`~/.gemini/antigravity-cli/brain/<sessionId>/.system_generated/swarm/`) is cleaner than protobuf scraping, but still couples to CLI on-disk layout until `agy acp` emits native board events. | **Needs owner decision**: Ship Phase 1 (`/swarm` + forwarded elicitations + `sage_create_artifact`) immediately in M1–M4; gate M5 (`AGY-11`) behind owner sign-off on whether to wait for upstream ACP board notifications or enable the opt-in bounded JSON/JSONL board reader. |
| **R5** | **`agy` CLI update churn** | `agy` ships frequent minor releases (`v1.5.1` -> `v1.5.19`). | `characterise_against` treats `> 1.5.19` as `NewerThanTested` (`runs_tested_features() == true`) while keeping capability checks strictly dynamic from `initialize` and `session/new`. |
| **R6** | **ACP `session/new` `mcpServers` eager-budget eviction (`antigravity-cli#1530`)** | `agy acp` sets `ForceAllToolsEager = true` on `session/new` `mcpServers`, pooling them against a 20k-token (~53 KB) customization budget with largest-first silent eviction. | Never forward arbitrary user MCP servers via ACP `session/new` `mcpServers` to Antigravity (let `agy` lazy-load them from `~/.gemini/config/mcp_config.json`), keep `sage-browser` tool schemas compacted under strict byte-budget unit tests (<= 9.5 KB normal / <= 11 KB with `cdp`, max single tool <= 1.8 KB). |
