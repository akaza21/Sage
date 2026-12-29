# Harness Surface Spec: Claude Code (`claude-code-sdk`)

- **Harness ID:** `claude-code`
- **Binding ID:** `claude-code-sdk` (`crates/sage-binding-claude`)
- **Latest Checked CLI / SDK Surface:** Claude Code CLI `2.1.346`, `@anthropic-ai/claude-agent-sdk` `0.3.346` (wire contract pinned to `2.1.332` in `crates/sage-acp-protocol/src/wire/claude.rs`; minimum admitted CLI: `2.1.300`)
- **Transport:** Out-of-process stdio NDJSON (`--output-format stream-json --input-format stream-json --verbose --include-partial-messages`)
- **Owner:** Rust backend (`sage-binding-claude`, `sage-acp-core`, `sage-acp-protocol`, `sage-acp-runtime`, `sage-acp-service`, `sage-acp-store`) -> `sage-ui-model` -> `apps/sage-gpui`

---

## 1. Discovery, Admission & Process Containment

- **Discovery (`sage-harness-catalog`):** Locates the native `claude` / `claude.exe` binary on PATH or `~/.local/bin` (refusing untrusted shims). The npm package names its program `claude.exe` on every system. Reads `claude --version` and verifies `ReleaseVersion >= 2.1.300`.
- **Admission & Drift (`crates/sage-binding-claude/src/sdk/admission.rs`):**
  - Resolves canonical executable path (`sage_acp_core::claude_sdk_executable`), hashes SHA-256 + byte length, computes domain-separated `binding_digest` (`sage:claude-code-sdk:v1:`).
  - Revalidates canonical path and digest before every launch; on drift, re-admits or fails closed with `HarnessUnavailableReason::DriftDetected`.
  - Characterisation: `2.1.x` (`>= 2.1.300`, non-prerelease) is `Characterised`; newer minor/major lines or prereleases are `NewerThanTested`; `< 2.1.300` is `Uncharacterised` (`VersionTooOld`).
- **Launch Flags (`SDK_ARGS` + session args):**
  - Fixed: `--output-format stream-json --input-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --permission-mode default --setting-sources user,project,local`.
  - `--allow-dangerously-skip-permissions` follows, except for root outside a sandbox that Claude Code knows (`IS_SANDBOX=1` or `CLAUDE_CODE_BUBBLEWRAP=1`): Claude Code refuses to start with it there, so Sage leaves it out and does not offer `Full access`.
  - Session: `--session-id <uuid>` (new) or `--resume <id>` (plus optional `--resume-session-at <turn_uuid>` validated against transcript cut). Optional `--model <id>` when non-default. Optional `--mcp-config <json>` and `--allowedTools <artifact_tools>` when Sage MCP / Artifact tools are admitted.
  - Probe-only flags (`crates/sage-binding-claude/src/sdk/probe.rs`): appends `--strict-mcp-config --settings '{"disableAllHooks":true}'` so startup model/command/usage probes never execute user hooks or external MCP servers.
- **Session Environment (`SESSION_ENVIRONMENT`):**
  - `CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING=true`
  - `CLAUDE_CODE_FORWARD_SUBAGENT_TEXT=1` (also requested via `initialize` `{ "forwardSubagentText": true, "perTaskStopAffordance": true }`)
  - `ENABLE_TOOL_SEARCH=false`
  - Inherits the user's whole environment (`sage_acp_core::inherited_environment`) except `SAGE_*` and the variables of a parent agent session; an unset or empty `CLAUDE_CONFIG_DIR` stays unset.
- **Process Tree Isolation:** Contained via Windows Job Object (`sage_process::process_tree::ProcessTree`) or Unix process group (`sage_process::process_group::ProcessGroup`). Reaped deterministically on session close or timeout.

---

## 2. Wire Protocol Surface (`stream-json` SDK Protocol)

### 2.1 Outbound Control Requests (`type: "control_request"`)

| Control Subtype | Sage Trigger | Unified Backend / UI Target |
|---|---|---|
| `initialize` (`perTaskStopAffordance: true`, `forwardSubagentText: true`) | Session startup & command refresh | `SessionSettings` (models, effort levels, permission modes), `CommandState` (`available_commands`), goal support detection |
| `get_settings` | Probe (`probe.rs`) | Reads `/effective/permissions/defaultMode` (`manual` -> `default`) for launch access mode default |
| `get_usage` (`skip_behaviors: true`) | Startup/background quota probe & `AcpService::read_usage_with_rpc` | `UsageSnapshot` -> `UsageCell` -> SQLite `provider_usage` -> GPUI split-arc ring & headerless Claude popover |
| `set_permission_mode` | `ConfigIntent::AccessMode` | Updates live `SessionAccessMode` (`ReadOnly`/`Plan`, `Ask`, `AcceptEdits`, `Auto`, `FullAccess`) |
| `set_model` | `ConfigIntent::Model` | Updates live session `SessionConfig` (models & effort levels `low\|medium\|high\|xhigh\|max` bound at launch / config) |
| `interrupt` | `AdapterCommand::Cancel` | Interrupts active turn cleanly, reconciles in-flight tools |
| `stop_task` | Overview background task Stop button | Terminates tracked background task (`task:<id>`) |
| `rewind_files` | Turn undo / file checkpoint restore | Restores SDK checkpointed files via `sage-acp-service::turn_undo` |
| `can_use_tool` / `elicitation` (`control_response`) | User approval / answer | Resolves `ServerRequest` approval cards or elicitation prompts. A typed refusal reaches Claude as the user's words. When a turn ends while a background subagent still asks, its request is asked again in a new turn, unless the user stopped the turn. An MCP form still open then is cancelled |

### 2.2 Inbound Frame Mapping (`crates/sage-binding-claude/src/sdk/bridge/`)

| Claude SDK Frame / Subtype | Binding Handler | Unified Protocol / Store (`sage-acp-*`) | UI Projection (`sage-ui-model` / `sage-gpui`) |
|---|---|---|---|
| `stream_event` (`message_start`, `content_block_start`, `text_delta`, `thinking_delta`) | `inbound.rs`, `stream_tool.rs`, `stream_artifact.rs` | `AdapterEvent::Item` (`Text`, `ThoughtSummary`) streaming deltas; early tool start | Live streaming markdown + collapsible `Thought for Xs` block |
| `assistant` (`text`, `tool_use`, `server_tool_use`, `mcp_tool_use`, `*_tool_result`) | `inbound.rs`, `tools.rs` | Normalized `ToolCall` / `ToolResult`, `Plan`, `ChildThreadItem`, `Image` | Unified collapsible tool-turn timeline (Commands, Reads/Searches, Viewed Images, Tool Calls, File Edits, Subagents) |
| `user` (`tool_result`, `tool_use_result.originalFile`, nested `parent_tool_use_id`) | `inbound.rs`, `subagents.rs`, `task_plan.rs` | Completes tool calls, attaches bounded pre-edit diff snapshots (`<= DIFF_SIDE_BYTES_MAX`), extracts base64 images (`result_images`), updates `TaskCreate`/`TaskUpdate`/`TaskList` plan, routes nested subagent frames | Tool completion, per-file Diff tab payload, Viewed Images filmstrip, Overview `Tasks` stepper, subagent transcript |
| `tool_progress` | `inbound.rs`, `subagents.rs` | Streaming progress / elapsed updates on active tool or subagent | Live tool / subagent status pill |
| `system` (`init`) | `notices/startup.rs` | Bounded startup diagnostics (capped at `MAX_STARTUP_NOTICES = 16`) | Calm session notice if errors exist |
| `system` (`status`) | `notices.rs` | `SessionActivity` (`compaction`), live `ModeUpdated` | Compaction indicator & synced access mode pill |
| `system` (`compact_boundary`) | `notices.rs` | Updates `context_tokens` + completed `compaction` activity (`pre -> post tokens`) | Composer context ring update + compaction row |
| `system` (`api_retry`) | `notices.rs` | `SessionActivity` (`retry`, attempt `N of M`, HTTP status) | Inline retry status notice |
| `system` (`hook_started\|hook_progress\|hook_response`) | `notices.rs` | `SessionActivity` (`hook:<id>`) | Overview activity & notice |
| `system` (`task_started\|task_progress\|task_updated\|task_notification`, `background_tasks_changed`) | `tasks.rs`, `subagents.rs` | `SessionActivity` (`backgroundTask` or `subagent`, `stoppable: true`, `command_line`), registers bounded `OutputSource::File` for `output_file` | Overview `Background Tasks` (with Stop + output inspection) & `Subagents` |
| `system` (`commands_changed`) | `notices.rs`, `commands.rs` | Updates `CommandState` (`available_commands`) | Live `/` slash-command popover catalog |
| `system` (`local_command_output`) | `notices.rs` | Streams command output text into transcript | Real slash command output in transcript |
| `system` (`model_refusal_fallback` / `model_refusal_no_fallback` / `permission_denied` / `session_writes_lost` / `notification` / `informational`) | `notices.rs` | `SessionNotice` (`Info`/`Warning`/`Error`), `TurnModel` update on fallback | Calm inline banner / turn model update |
| `rate_limit_event` | `limits.rs` | `BridgeEvent::RateLimitWindow` -> `UsageCell::upsert_window` + `UsageLimitNotice` | Real-time Claude ring + headerless quota popover update |
| `auth_status` | `notices.rs` | `BridgeEvent::AuthRequired` or warning notice | Actionable sign-in diagnostic |
| `active_goal` | `goal.rs` | Tracks session goal state | Thread overview goal context |
| `result` | `inbound.rs`, `usage.rs` | `TurnTerminal`, `context_window` (`modelUsage`), monotonic delta `TurnSpendReport` (`anthropic`, tokens + USD cost) | Turn completion, composer context ring %, spend ledger |

---

## 3. Tool-Call Taxonomy -> Unified GPUI Turn Buckets

All Claude tool calls map into `ToolCategory` (`crates/sage-binding-claude/src/sdk/tools.rs`) with zero UI branching on Claude names:

| Claude Tool Names | `ToolCategory` | Unified GPUI Turn Bucket |
|---|---|---|
| `Bash`, `PowerShell`, `Monitor`, `TaskStop`, `CronCreate`, `CronDelete`, `ScheduleWakeup`, `RemoteTrigger`, `code_execution`, `bash_code_execution` | `Execute` | **Commands** (`Ran N commands`, monospace command, exit code parsed from `Exit code N`, duration, bounded stdout/stderr) |
| `Read` (non-plan path), `TaskList`, `TaskGet`, `ListAgents`, `CronList`, `ReadNotifications` | `Read` | **File reads & searches** (`Read N files, searched workspace`, clickable file paths peeking in right pane) |
| `Read` returning image blocks (`image/png`, `image/jpeg`, `image/webp`) or `tool_result` with admitted base64 images | `Read` / `Image` payload | **Viewed images** (`Viewed N images`, horizontal filmstrip + click-to-zoom Lightbox) |
| `Grep`, `Glob`, `ToolSearch` | `Search` | **File reads & searches** (`Read N files, searched workspace`) |
| `Write`, `Edit`, `MultiEdit`, `NotebookEdit`, `text_editor_code_execution`, `Artifact` | `Edit` | **File edits summary** (bounded per-chat file diff list; clicking opens per-file Diff tab) |
| `WebSearch`, `web_search` | `WebSearch` | **Tool calls** (`Called N tools`) |
| `WebFetch`, `web_fetch` | `Fetch` | **Tool calls** (`Called N tools`) |
| `mcp__*`, `ListMcpResources`, `ReadMcpResource`, `ReadMcpResourceDir`, `RefreshMcpTools` | `Mcp` | **Tool calls** (`Called N tools`, formatted `<server>: <tool>`) |
| `Skill`, `Workflow`, `ProposeSkills`, `PushNotification`, `ReportFindings` | `Extension` | **Tool calls** (`Called N tools`) |
| `AskUserQuestion` / MCP `elicitation` | `PermissionRequest` (`user_input`) | **Docked Question Card** (`question_card.rs`, submitting `PermissionDecision::Answer(UserInputAnswers)`) |
| `Task`, `Agent`, `SendMessage` | `Subagent` (`ChildThreadItem`) | **Subagent turns** (inline row with Claude starburst, role, duration; clicks open read-only child transcript via `AcpService::read_child_transcript`) |
| `TodoWrite`, `TaskCreate`, `TaskUpdate`, `TaskList` | `NormalizedPlanEntry[]` | **Overview `Tasks` stepper** (agent-owned vertical stepper; never manual `Steer plan`) |
| `Read`/`Write`/`Edit` on `/.claude/plans/` | `Think` | **Thinking / planning activity** |
| `EnterPlanMode`, `ExitPlanMode`, `EnterWorktree`, `ExitWorktree`, `ProposeGoal` | `SwitchMode` | Mode transition / approval prompt |

---

## 4. Models, Effort Levels & Access Modes

- **Live Models (`2.1.346` `initialize` probe):** `opus` (`Opus 5.5`), `fable` (`Fable 5.2`), `sonnet` (`Sonnet 5.5`), `haiku` (`Haiku 5.5`), plus older releases (`claude-fable-5-1`, `claude-sonnet-5`, `claude-opus-5`, `claude-fable-5`, `claude-opus-4-8`, `claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-4-6`, `claude-haiku-4-5-20251001`). Filters out synthetic `"default"` row; marks first concrete model default.
- **Effort Levels:** Probed per model from `supportsEffort` + `supportedEffortLevels` (`low`, `medium`, `high`, `xhigh`, `max`). Projected into composer cascading `Effort >` submenu.
- **Access Modes:** Maps Sage `SessionAccessMode` (`Plan`, `Ask`, `AcceptEdits`, `Auto`, `FullAccess`) to Claude `--permission-mode` / `set_permission_mode` (`plan`, `default`, `acceptEdits`, `auto`, `bypassPermissions`). Every agent shows the same names: `Supervised`, `Auto-accept edits`, `Plan`, `Auto` and `Full access`. A mode that the person's or their administrator's Claude settings switch off (`disableBypassPermissionsMode`, `disableAutoMode`) isn't listed. Settings of a single project aren't read for this; Claude then refuses the mode itself.
- **Approvals:** A command shows with its line breaks. A file card says whether Claude creates, edits or overwrites the file, and shows the lines that change. Recognized secrets are hidden in both, and only the piece that is secret or unclear, not the whole text, unless Sage cannot tell where the secret ends. A question from an MCP server names the server. When Claude suggests a rule, the card offers to allow it for this session only, and in this project for this person if Claude suggests that, and names the rule that Claude will save. When the suggestion switches to accepting edits, the card offers only that, for this turn, and saves no rule. It never offers to save a rule for everyone in the project or for all projects, and it leaves rules already in Claude's files alone. For every agent, a message typed while the agent asks a question is the answer, if it fits the first unanswered question and completes the card. In every other case, such as an approval, a secret, an attachment or a card with more open questions, the message declines the request first, and then goes to the agent: at once if the agent takes messages during a turn, else after the turn. A message that starts with `/` declines nothing and waits for the turn to end. An answer that fails goes to the agent as a normal message. If the decline fails, the message stays in the queue. Starting an approved plan turns the Plan switch off for that chat, also in what is saved. A chat whose access mode is `Plan` moves to the mode the person started in: `Supervised` or `Auto-accept edits`.

---

## 5. Provider Usage & Quota

- **Primary Probe (`get_usage` with `skip_behaviors: true`):**
  - Reads `subscription_type` (e.g. `"max"`), `rate_limits_available`, and `rate_limits`:
    - `five_hour` (`300` mins, label `None` -> displayed as `5-hour`)
    - `seven_day` (`10080` mins, label `None` -> displayed as `Weekly`)
    - `seven_day_opus` (`Opus`), `seven_day_sonnet` (`Sonnet`)
    - `model_scoped[]` (`display_name`, `utilization`, `resets_at`) — e.g., **`Fable`** (`1%` used -> `99%` remaining).
    - **2.1.346 forward-compatibility (`rate_limits.limits[]`):** Also parses `limits[]` entries (`kind: "session"`, `"weekly_all"`, `"weekly_scoped"` with `scope.model.display_name` and `percent`) as fallback whenever `five_hour`/`seven_day`/`model_scoped` are absent or null.
- **Live Push (`rate_limit_event`):** Upserts recognized windows (`5h`, `7d`, `opus`, `sonnet`) into the `UsageCell` (seeded when `known_usage` is fresh within `USAGE_REFRESH_COOLDOWN`); incremental live snapshots (without plan/credits) merge every accumulated window via `ProviderUsageStore::merge_quota_window` so stored sibling windows (e.g. `Fable`, which refreshes via `get_usage`) are preserved across multiple event kinds even after cache expiry, emitting a coalesced trailing `QuotaUpdated` event to GPUI.
- **Degradation:** If `rate_limits_available: false` (e.g., API key billing) -> `UsageProbeOutcome::Unavailable` clears stale stored rows and surfaces calm sign-in / API-billing guidance (`claude auth login`, or API billing has no quota window). Transient failures retain cached rows with an age indicator.

---

## 6. Slash Commands (`/`)

- **Sources:**
  1. Pre-session: `probe::known_commands` (from startup `initialize`) merged through `known_commands.json` (`place_commands`) + Sage built-in commands.
  2. Live session: `initialize` response + `system` `commands_changed` notifications updating `CommandState`.
- **Classification:** `builtin` -> `CommandSource::Builtin`; `plugin:cmd` -> `CommandSource::Plugin` (with plugin label); skills/custom -> `CommandSource::Skill` / `CommandSource::Extension`. Commands starting with `(removed)` are excluded.
- **Execution:** Dispatched via `CommandDispatch::Prompt` (sending `/command args` to active session -> `local_command_output` or assistant response), `CommandDispatch::Action` (native control e.g. `/compact`), or Sage UI action.

---

## 7. Error Handling & Bounds

- Missing binary, version `< 2.1.300`, or executable drift -> `HarnessUnavailableReason`, never panics, composer shows clear remediation.
- Auth errors (`auth_status` or `assistant.error`) -> `BridgeEvent::AuthRequired`, keeps user draft intact.
- Malformed or oversized frames -> bounded reader + redaction (`redact_reply`), never wedges the runtime lane.
- Bounds: `MAX_TRACKED_TOOLS`, `TRACKED_TASKS = 64`, `MAX_STARTUP_NOTICES = 16`, `MAX_PLAN_ENTRIES`, `MAX_USAGE_WINDOWS = 8`, `DIFF_SIDE_BYTES_MAX`, max 4 admitted images per tool result.

---

## 8. Gaps Addressed in This Integration

1. Parse `rate_limits.limits[]` (`session`, `weekly_all`, `weekly_scoped` with `scope.model.display_name`) as forward-compatible fallback alongside `five_hour`/`seven_day`/`model_scoped` in `crates/sage-binding-claude/src/sdk/bridge/usage.rs`.
2. Wire `AcpService` + `apps/sage-gpui` runtime to invoke startup/refresh `probe_usage` and push `ProviderUsageSummary` into GPUI's left-rail Claude split-arc ring and headerless compact popover (`5-hour`, `Weekly`, `Fable`).
3. Surface pre-session probed slash commands (`probe::known_commands`) alongside live session commands in GPUI's `/` popover so `/` works immediately even on a cold `New chat`.
4. Ensure Claude `Read` tool results with base64 images AND image file paths feed the unified `Viewed images` filmstrip and Lightbox in GPUI.
