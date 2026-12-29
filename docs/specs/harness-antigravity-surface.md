# Harness Surface Spec: Antigravity (`antigravity-acp`)

- **Harness ID:** `antigravity`
- **Binding ID:** `antigravity-acp` (`crates/sage-binding-acp`)
- **Latest Checked CLI / ACP Surface:** `agy 1.5.30` (minimum admitted CLI: `1.5.1`; characterised baseline constant remains `1.5.19` in `crates/sage-acp-core/src/characterisation.rs`, with newer builds running as `NewerThanTested`)
- **Transport:** Out-of-process Standard ACP JSON-RPC 2.0 over stdio (`agy acp`)
- **Owner:** Rust backend (`sage-binding-acp`, `sage-acp-core`, `sage-acp-protocol`, `sage-acp-runtime`, `sage-acp-service`, `sage-acp-store`) -> `sage-ui-model` -> `apps/sage-gpui`

---

## 1. Discovery, Admission & Process Containment

- **Discovery (`sage-harness-catalog`):** Locates native `agy` / `agy.exe` binary (e.g. `%LOCALAPPDATA%\agy\bin\agy.exe` on Windows; rejects `.cmd`/`.bat` shims for direct launch). Reads `agy --version` and normalizes optional `"agy "` / `"antigravity "` prefix.
- **Admission & Drift (`crates/sage-binding-acp/src/antigravity.rs`, `profile.rs`):**
  - Verifies dotted-numeric version `>= 1.5.1`, canonical regular executable file, SHA-256, and byte length.
  - Revalidates before every launch or probe; fails closed on drift.
  - Launch args: `agy acp` (+ optional `--sandbox`, `--add-dir <path>`; note `--process-per-session` is no longer required for HTTP MCP in `agy 1.5.26+`, though kept compatible when older versions or isolation require it).
  - Environment: the user's whole environment (`sage_acp_core::inherited_environment`) plus `ANTIGRAVITY_LAUNCH_ENV`; it carries `GEMINI_API_KEY` and the Vertex AI variables when they are set.
- **Process Containment:** Both `agy acp` sessions and `agy` CLI probes (`antigravity_probe.rs`) run inside `ProcessTree` (Windows Job Object) / `ProcessGroup` (Unix) with strict timeout and zero-orphan cleanup.

---

## 2. Live `agy 1.5.30` ACP Protocol & CLI Surface

### 2.1 Verified `initialize` Capabilities (`agy acp` v1.5.30)

```json
{
  "protocolVersion": 1,
  "agentInfo": { "name": "Antigravity ACP Server", "version": "1.5.30" },
  "agentCapabilities": {
    "loadSession": true,
    "promptCapabilities": { "image": true, "audio": true, "embeddedContext": true },
    "sessionCapabilities": { "resume": {}, "close": {}, "load": {}, "list": {}, "additionalDirectories": {}, "fork": {} },
    "mcpCapabilities": { "http": true },
    "auth": { "logout": {} },
    "_meta": { "antigravity": { "tier": true, "systemPrompt": { "append": true }, "autoReview": true, "turnUsage": true } }
  },
  "authMethods": [
    { "id": "oauth-personal", "name": "Continue with Google" },
    { "id": "gemini-api-key", "name": "Gemini API key" },
    { "id": "agent-platform", "name": "Gemini Enterprise Agent Platform" }
  ]
}
```
*(When the client advertises terminal auth capability, `terminal-login` with `args: ["--login"]` is also offered.)*

### 2.2 Notable `agy` CLI Additions (`1.5.20 -> 1.5.30`)

- **`agy usage --json` (`1.5.22+`):** Dedicated fast non-interactive account quota command. Returns structured JSON immediately when signed in, and **fails fast (<200ms)** with exit code 1 when signed out (unlike `agy -p /usage --output-format json`, which blocks for 60s waiting on interactive OAuth when signed out!). In `1.5.28/1.5.29+`, buckets without quota omit `remaining_fraction` rather than emitting `0` — parser skips absent fractions gracefully instead of reporting false `100%` used.
- **`agy login --status` / `agy login --no-browser` / `agy logout` (`1.5.28+`):** Non-interactive auth status check (`0` signed in, `1` signed out).
- **`session/fork` & step-keyed `messageId` (`1.5.23` / `1.5.28`):** Native ACP conversation fork and stable message correlation.
- **HTTP MCP in single-process ACP (`1.5.26+`):** HTTP MCP servers work directly without spawning per-session worker processes.
- **Multimodal attachments (`1.5.27+`) & `autoReview` (`1.5.25+`):** Image/audio/video/PDF support and optional auto-review metadata.
- **Saved `settings.json` permissions honored in `agy acp` (`1.5.30`).**

### 2.3 ACP Methods & `session/update` Mapping (`crates/sage-binding-acp/src/translator/`)

| ACP Method / `sessionUpdate` Kind | Binding Handler | Unified Protocol / Store (`sage-acp-*`) | UI Projection (`sage-ui-model` / `sage-gpui`) |
|---|---|---|---|
| `initialize`, `authenticate`, `session/new`, `session/load`, `session/resume`, `session/close`, `session/set_mode`, `session/set_config_option`, `session/prompt`, `session/cancel` | `runtime.rs`, `runtime/ingress/` | Standard ACP session lifecycle, dynamic model/effort/mode config, turn streaming & cancel (`session/fork` is advertised by `agy 1.5.30` and not yet wired in `sage-binding-acp`) | Full harness session lifecycle without vendor branching |
| `agent_message_chunk` (text / image) | `translator.rs`, `translator/images.rs` | Streaming `NormalizedPayload::Text` or admitted `NormalizedPayload::Image` (base64 PNG/JPEG/WebP, URI rejected fail-closed) | Live streaming markdown + `Viewed images` filmstrip/Lightbox |
| `agent_thought_chunk` | `translator.rs` | Streaming `NormalizedPayload::ThoughtSummary` | Collapsible `Thought for Xs` block |
| `tool_call`, `tool_call_update` (`content`, `diff`, `terminal`) | `translator.rs`, `translator/events.rs` | Normalized `ToolCall` (`Execute`, `Read`, `Search`, `Edit`, `Fetch`, `WebSearch`, `Mcp`, `Other`), `FilePair` pre/post diff pairs, `SafeResourceLocation` | Unified collapsible tool-turn timeline + bounded per-chat file-edits summary |
| `tool_call` with subagent shape (`invoke_subagent` / `Task` / `Agent` or `Prompt`+`Role`) | `translator/collaboration.rs` | `AdapterEvent::ChildThreadItem` (`NormalizedPayload::Collaboration`), `ChildLiveItem` (prompt + report), `ChildTurnStatus` | Inline **Subagent turns** row (full-color Antigravity mark, role, duration) -> clickable full read-only child transcript |
| `invoke_subagent` that ends without output, and calls named `<subagent id>:<call id>` | `translator/silent_subagents.rs` | `agy` 1.6.4 calls the launch completed at once and never reports the subagent's end or answer. In `auto` mode it does not report the subagent's calls either. The subagent counts as working until the turn ends. Its calls are copied to its transcript (`ChildLiveItem`) only when no other launch could be meant | Inline Subagent row, its tab with its steps, and Overview |
| `subagent_spawned`, `subagent_state_update` | `translator/async_activity.rs` | Correlates alias -> `CollaborationTrack`, streams child output (`ChildLiveItem`), updates `ChildTurnStatus` and `SessionActivity` (`subagent`) | Inline Subagent row + Overview `Subagents` & clickable transcript |
| `async_task_spawned`, `async_task_progress`, `async_task_state_update` | `translator/async_activity.rs` | `SessionActivity` (`async:<id>`, `kind: "backgroundTask"`, bounded `label`, `command_line`, `progress`, `state`) | Overview `Background Tasks` section |
| `plan` | `translator.rs` | `NormalizedPlanEntry[]` (`Pending`, `InProgress`, `Completed`, `Failed`, `Skipped`) | Overview vertical `Tasks` stepper |
| `usage_update` | `translator/usage.rs` | Context window usage + `TurnSpendReport` + `UsageLimitClassification` | Composer context ring % & spend ledger |
| `available_commands_update` | `runtime/ingress/` (`sage_acp_core::update_commands`) | Updates `CommandState` (`available_commands`) | Live `/` slash-command popover |
| `current_mode_update`, `config_option_update`, `session_info_update` | `runtime/ingress/safety.rs` | Syncs active access mode, model/effort config, and session title | Composer pills & sidebar row title |
| `session/request_permission` | `runtime/ingress/` | `ServerRequest` -> `NeedsInput` rail status | Inline approval card & `Needs input` sidebar bucket |
| Unknown `sessionUpdate` | `surface.rs` | `UnmappedUpdate::Surfaced` with bounded raw kind | Forward-compatible diagnostic without crashing |

---

## 3. Tool-Call Taxonomy -> Unified GPUI Turn Buckets

| ACP `tool_call.kind` / Shape | `ToolCategory` | Unified GPUI Turn Bucket |
|---|---|---|
| `execute` / `terminal` | `Execute` | **Commands** (`Ran N commands`, command, exit status, bounded output) |
| `read` (non-image) | `Read` | **File reads & searches** (`Read N files, searched workspace`, clickable paths peeking right pane) |
| `read` of image files / `agent_message_chunk` image / image tool results | `ImageView` / `NormalizedPayload::Image` | **Viewed images** (`Viewed N images`, horizontal filmstrip + Lightbox) |
| `search` | `Search` | **File reads & searches** (`Read N files, searched workspace`) |
| `edit` / `delete` / `move` (with `diff` content) | `Edit` / `Delete` | **File edits summary** (bounded per-chat diff list -> per-file Diff tab) |
| `fetch` / `web_search` | `Fetch` / `WebSearch` | **Tool calls** (`Called N tools`) |
| `mcp` / `other` | `Mcp` / `Other` | **Tool calls** (`Called N tools`) |
| `subagent` / `invoke_subagent` | `Subagent` (`ChildThreadItem`) | **Subagent turns** (inline row + read-only transcript viewer) |
| `think` | `Think` | **Thinking** (`Thought for Xs`) |

---

## 4. Models, Effort Levels & Access Modes

- **Models (`agy models` probe in `antigravity_models.rs`):** Parses `<id>\t<displayName>` rows, folds effort suffixes (`-low`, `-medium`, `-high`, `-xhigh`, `-max`) into `ModelOption.effort_levels` on the base model family (e.g., `gemini-4-pro`, `gemini-4-neon`, `gemini-3.5-pro`). When live session starts, `session/new` `configOptions` further synchronizes exact active model and effort options.
- **Access Modes:** `mode_governed_access: true` — maps Sage `SessionAccessMode` to ACP `session/set_mode` (`plan`, `default`, `accept-edits`, `auto`), with `agy acp` `1.5.30` honoring configured permissions.
- **Plan:** `plan` is an access mode here, not a switch. **Implement plan** goes back to the access the chat had before Plan, or to `Supervised` when Sage no longer knows it, for example after a restart.
- **Its own files:** What the agent writes in its own session folder (`implementation_plan.md`, `task.md`, `walkthrough.md`) shows as a step and never counts as a changed project file. In Plan mode, `implementation_plan.md`, or else another Markdown file directly in that folder that is not `task.md` or `walkthrough.md`, becomes the plan card (`runtime/ingress/own_files.rs`).

---

## 5. Provider Usage & Quota

- **Primary Probe (`antigravity_usage.rs` + `antigravity_probe.rs`):**
  - Chooses **`agy usage --json`** when the admitted version is `>= 1.5.22` (fast-fail when signed out — never hangs on OAuth!), and falls back to `agy -p /usage --output-format json` only on older `1.5.1..1.5.21` binaries. Uses an 18s deadline for usage and caches `/credits` for 5 minutes so refresh does not block faster providers (each harness publishes incrementally).
  - Parses `command.data.groups[]` -> `buckets[]` (`remaining_fraction` / `remainingFraction`, `window`, `reset_time` / `resetTime`), formatting concise labels from the live groups (e.g. `Gemini Models` -> `5h · Gemini` / `Gemini Weekly`, `Claude and GPT models` -> `5h · Claude/GPT` / `Claude/GPT Weekly`, or `5h · Pro` / `5h · Neon` / `Weekly` when reported) and skipping buckets where `remaining_fraction` is omitted (`agy 1.5.28+`).
  - Optionally enriches with `remaining_credits` via `/credits` ONLY when usage succeeded (authenticated), preventing interactive OAuth hangs when signed out!
- **Degradation:** When the usage probe detects signed-out state (`agy usage --json` exit 1 or pre-1.5.22 `-p /usage` auth-required prompt), `UsageProbeOutcome::Unavailable` clears stale SQLite rows so the ring renders track-only (never a false 100% full ring) and the headerless popover shows calm sign-in guidance (`agy login` or `agy acp --login`). Live ACP `-32000 Authentication required` separately records offered auth methods and sign-in notice. Transient network/timeout failures preserve cached rows with a relative age label.

---

## 6. Slash Commands (`/`)

- **Pre-session & Live Catalog:**
  - Live ACP `available_commands_update` populates `CommandState` with Antigravity's advertised slash-command catalog (persisted off-thread into draft commands for future cold chats).
  - Pre-session cold chats before any persisted catalog show Sage's built-in commands (including `/usage`, `/changes`, `/overview`, `/plan`, `/new`, `/settings`).
- **Dispatch:** Sent through `session/prompt` (or Sage built-in / native control when mapped) with real backend responses rendered cleanly in the transcript.

---

## 7. Error Handling & Bounds

- Missing `agy` binary, `.cmd` shim, version `< 1.5.1`, or binary drift fails closed cleanly with actionable status.
- `-32000 Authentication required` records offered `authMethods` (`oauth-personal`, `gemini-api-key`, `agent-platform`, `terminal-login`) and surfaces calm sign-in instructions without panicking or losing drafts.
- Image URIs are rejected fail-closed (`images.rs`) to prevent arbitrary local file / UNC exfiltration; only admitted bounded base64 payloads pass.
- Bounds: `MAX_TRACKED_ASYNC = 64`, `MAX_TRACKED_TOOLS`, `MAX_MODEL_LINES = 128`, `PROBE_OUTPUT_BYTES_MAX = 64 KiB`, `MAX_USAGE_WINDOWS = 8`.

---

## 8. Gaps Addressed in This Integration

1. Upgrade `crates/sage-binding-acp/src/antigravity_usage.rs` to version-gate **`agy usage --json`** (`>= 1.5.22`, fast-fail when signed out, fallback to `-p /usage` on `1.5.1..1.5.21`), skip buckets with omitted `remaining_fraction`, cache `/credits` for 5 minutes, and return `UsageProbeOutcome::Unavailable` on sign-out so stale quota clears cleanly.
2. Refine `crates/sage-binding-acp/src/antigravity_usage.rs` window labeling against real `command.data.groups[]` payloads (`5h · Gemini`, `Gemini Weekly`, `5h · Claude/GPT`, `Claude/GPT Weekly`, `5h · Pro`, `5h · Neon`, `Weekly`) matching the finalized Antigravity headerless compact popover.
3. Update `profile.rs` remediation to mention `agy login` / `agy acp --login` and wire `apps/sage-gpui` runtime to probe Antigravity quota incrementally (on discovery, `/usage`, or popover refresh) into the full-color PNG Antigravity split-arc ring and headerless compact popover.
4. Ensure Antigravity `read` image paths and `agent_message_chunk` images project into the unified `Viewed images` filmstrip + Lightbox, and `subagent_*` / `async_task_*` events project cleanly into inline Subagent rows, child transcript viewer, and Overview.
