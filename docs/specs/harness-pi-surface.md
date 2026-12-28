# Harness Surface Spec: Pi (`pi-rpc`)

- **Harness ID:** `pi`
- **Binding ID:** `pi-rpc` (`crates/sage-binding-pi`)
- **Latest Checked CLI / Package Surface:** `@earendil-works/pi-coding-agent` `1.10.0` (latest published; legacy `@mariozechner/pi-coding-agent` ended at `0.73.1`), installed locally `1.5.0`
- **Transport:** Out-of-process stdio NDJSON RPC (`node <pi-entrypoint> --mode rpc` with Sage bridge extension `crates/sage-binding-pi/src/bridge/extension.mjs`)
- **Owner:** Rust backend (`sage-binding-pi`, `sage-acp-core`, `sage-acp-protocol`, `sage-acp-runtime`, `sage-acp-service`, `sage-acp-store`) -> `sage-ui-model` -> `apps/sage-gpui`

---

## 1. Discovery, Admission & Process Containment

- **Discovery (`sage-harness-catalog`):** Locates `pi` (`pi` / `pi.cmd` from npm, pnpm, yarn, bun or Volta) and resolves Node executable + `@earendil-works/pi-coding-agent` (or legacy `@mariozechner/pi-coding-agent`) package manifest & entrypoint.
- **Admission & Drift (`crates/sage-binding-pi/src/native_admission.rs`):**
  - Verifies Node binary + Pi entrypoint SHA-256 and package version (`>= 1.5.0`, tested through `1.10.0` — verified `rpc-types.d.ts` and `agent-session.d.ts` have identical 33 `RpcCommand` and 23 `AgentSessionEvent` variants across `1.5.0..1.10.0`).
  - Revalidates digests before every launch; fails closed on drift.
- **Bridge Extension (`crates/sage-binding-pi/src/bridge/extension.mjs`):**
  - Loaded on live sessions to enforce Sage's `SessionAccessMode` tool authority (Read-only, Workspace edits, Supervised, Auto-accept edits, Full access), capture pre-edit file snapshots for per-file Diffs, provide default-on structured `todo` tool + `/todos` command (`sage.pi.plan.v1`), and expose `sage_*_artifact` tools when artifact capability is enabled.
- **Probe Isolation (`crates/sage-binding-pi/src/probe.rs`):**
  - Launches with `--mode rpc --no-session --no-tools --no-extensions --no-mcp --no-skills --no-prompt-templates --no-context-files --no-themes` so startup probing is fast, side-effect-free, and strictly bounded.

---

## 2. Wire Protocol Surface (`pi --mode rpc` NDJSON)

### 2.1 Outbound RPC Commands (`RpcCommand` — 33 Commands in `1.5.0..1.10.0`)

| RPC `type` | Sage Trigger | Unified Backend / UI Target |
|---|---|---|
| `get_state` | Startup & config sync | Active model (`provider:id`), `thinkingLevel`, `sessionId`, `sessionFile`, `isStreaming`, `autoCompactionEnabled` |
| `get_available_models` | Startup probe & model refresh | `ModelOption[]` with `provider`, `id`, `name`, `contextWindow`, `reasoning` capability |
| `get_available_thinking_levels` | After session open (`get_state`) and after `set_model` | Live session thinking levels for the active model (startup probe computes per-model levels directly from `reasoning` + `thinkingLevelMap` matching Pi's `getSupportedThinkingLevels`) |
| `get_commands` | Session ready & command refresh | Extension commands, prompt templates, and skills -> `CommandState` -> GPUI `/` slash-command popover |
| `get_session_stats` | `AcpService::read_usage_with_rpc` | `SessionSpend` (input/output/cache tokens, USD cost) & context usage (`UsageCell`) |
| `new_session`, `switch_session`, `fork`, `clone` | Session lifecycle & chat fork | Unified session/fork management |
| `set_model`, `set_thinking_level`, `set_auto_compaction` | `ConfigIntent` | Live model, effort, and compaction settings |
| `prompt`, `steer`, `follow_up`, `abort`, `clear_queue` | Turn submit, active steer, queued follow-up, Stop | Live turn execution, steering, cancellation |
| `compact` | `/compact` or `SessionControl::Compact` | Native context compaction |
| `extension_ui_response` | Approval / question dialog response | Resolves `extension_ui_request` dialogs cleanly (shell commands run as approved `bash`/`powershell` tool calls, not direct `bash` RPCs) |

### 2.2 Inbound Event Mapping (`AgentSessionEvent` — 23 Events in `1.5.0..1.10.0`)

| Pi RPC Event `type` | Binding Handler (`translator/events.rs`) | Unified Protocol / Store (`sage-acp-*`) | UI Projection (`sage-ui-model` / `sage-gpui`) |
|---|---|---|---|
| `agent_start`, `agent_end`, `agent_settled` | `events/turn.rs` | `TurnRunning` / `TurnTerminal` (`Completed`, `Failed`, `Interrupted`) | Turn lifecycle & sidebar urgency bucket |
| `message_start`, `message_update`, `message_end` (`text_delta`, `thinking_delta`) | `events/message.rs` | Streaming `NormalizedPayload::Text` & `NormalizedPayload::ThoughtSummary` | Streaming markdown & collapsible `Thought for Xs` block |
| `tool_execution_start`, `tool_execution_update`, `tool_execution_end` | `events/tool_result.rs` | Normalized `ToolCall` (`read`, `write`, `edit`, `grep`, `find`, `ls`, `bash`, `powershell`, MCP/extension tools), bounded streaming partial output, exit code (`structuredContent.exit_code`), admitted base64 `image` blocks | Unified collapsible tool-turn timeline (Commands, Reads/Searches, Viewed Images, Tool Calls, File Edits) |
| `compaction_start`, `compaction_end` | `events.rs` | `CompactionStarted` / `Completed` / `Failed` / `Interrupted` + warning notice | Compaction indicator |
| `auto_retry_start`, `auto_retry_end`, `summarization_retry_*` | `events/turn.rs` | Retry activity & final error detail on exhaustion | Calm inline retry notice |
| `thinking_level_changed` | `events.rs` | `ConfigurationChanged` -> refreshes `SessionConfig` | Synced composer effort pill |
| `session_info_changed` | `events.rs` | `AdapterOutput::Title` (sanitized & clipped) | Sidebar & header chat title |
| `extension_ui_request` | `events/permission.rs` | Permission approval / question prompt (`ServerRequest`) or plan/artifact bridge payload (`sage.pi.plan.v1`) | Inline approval/question card, Overview `Tasks` stepper, `Artifacts` |
| `extension_error` | `events.rs` | `SessionNotice` (`Error`, source `"Pi extension"`) | Calm diagnostic banner |
| `queue_update`, `entry_appended`, `turn_start`, `turn_end`, `bash_execution_update` | `events.rs` | Safely absorbed | Zero spurious unknown-event warnings |
| Unknown future events | `events.rs` | Bounded `AdapterOutput::Unsupported` (capped at `UNKNOWN_KINDS_PER_TURN`) | Forward-compatible degradation |

---

## 3. Tool-Call Taxonomy -> Unified GPUI Turn Buckets

| Pi Tool Name | `ToolCategory` | Unified GPUI Turn Bucket |
|---|---|---|
| `bash` (`powershell` runs via extension gating, declined in Read-only mode) | `Execute` / `Extension` (`shell_command` extracts `args.command`, `tool_exit_code` extracts `structuredContent.exit_code`) | **Commands** (`Ran N commands`) / **Tool calls** |
| `read` | `Read` (mapped `args.path` through `ResourceMapper`) | **File reads & searches** (`Read N files, searched workspace`, clickable paths peeking right pane) |
| `read` / tool results returning `type: "image"` (`mimeType`, `data`) | Admitted `NormalizedPayload::Image` (up to 4 per tool result, `IMAGE_BASE64_MAX` enforced) | **Viewed images** (`Viewed N images`, horizontal filmstrip + Lightbox) |
| `grep`, `find`, `ls` | `Search` | **File reads & searches** (`Read N files, searched workspace`) |
| `write`, `edit` (with bridge pre-edit snapshot) | `Edit` / `FileChange` | **File edits summary** (bounded per-chat diff list -> per-file Diff tab) |
| `todo` (Sage bridge extension `sage.pi.plan.v1`) | `NormalizedPlanEntry[]` | **Overview `Tasks` stepper** (agent-owned vertical stepper) |
| `sage_*_artifact` (Sage bridge extension) | `Artifact` | **Overview `Artifacts`** |
| MCP / custom extension tools | `Mcp` / `Extension` / `Other` | **Tool calls** (`Called N tools`) |

---

## 4. Models, Thinking/Effort Levels & Access Modes

- **Models:** Pi is BYOK / multi-provider (`anthropic`, `openai`, `google`, `openrouter`, local `llama.cpp`, etc.). `get_available_models` returns models configured with active credentials; when no provider credentials exist, `models` is empty (`[]`) and Sage surfaces the curated sign-in guidance (`Run \`pi\`. Then run /login.`) in the composer model menu without failing.
- **Thinking / Effort Levels (`reasoning` + `thinkingLevelMap` + `--thinking` launch flag):**
  - `probe.rs` + `translator/payload.rs` compute exact per-model `effort_levels` from each model's `reasoning` boolean and `thinkingLevelMap` (matching Pi's `getSupportedThinkingLevels`, so models without `xhigh` or `max` never advertise invalid levels).
  - Launch selection binds via `sage_binding_pi::launch_effort_option` + `--thinking <level>` (`native_runtime.rs`), and live session rediscovery runs after `get_state` and `set_model` while marking `pi.thinking` unreported until ready (note: Pi has no separate "default" thinking value once a level is set, so returning to "Default" keeps the session's current level).
- **Access Modes:** Pi has no modes of its own. `bridge/extension.mjs` sends each edit, command and extension tool to Sage, and Sage decides in Rust. Without the bridge only Read-only is offered. New chats start in Read-only unless Settings > Harnesses says otherwise, and Full access needs its confirmation.

| Mode | Edits in the workspace | Commands | Extension tools |
|---|---|---|---|
| Read-only | refused | refused, including `powershell` | ask |
| Workspace edits | ask | ask, except read-only commands | ask |
| Supervised | ask | ask | ask |
| Auto-accept edits | run | ask | ask |
| Full access | run | run | run |

- **In every mode** `read`, `grep`, `find` and `ls` run unasked, and Pi's edit tools write only inside the workspace and never to protected paths. A question from a user's own extension is always shown.
- **Don't ask again:** an approval of a command or an extension tool can stand for exactly the same request (same tool and arguments) until the session's process ends. Edits do not offer it, and Read-only neither offers nor uses it. One turn can ask at most 32 times; requests that run unasked do not count.

---

## 5. Provider Usage & Quota

- Pi is BYOK / local-model-centric and does **not** expose a global subscription 5-hour/weekly quota ring (matching the finalized design: the left rail renders the 3 subscription quota rings — Codex, Claude, Antigravity — above `Laptop`, while Pi reports per-session token/cost telemetry via `get_session_stats` into the composer context ring and SQLite spend ledger).

---

## 6. Slash Commands (`/`)

- **Pre-session & Live Catalog:**
  - Curated table `crates/sage-binding-pi/src/known_commands.json` classifies built-ins (`/compact` as native action, `/mcp` and `/session` as panel-only — filtered out of composer text dispatch, plus terminal-only metadata for `/tree`, `/login`, `/logout`). Pre-session drafts show Sage built-ins until a live session populates `get_commands` (extensions, prompt templates, skills, `/todos`).
  - Live `get_commands` RPC discovers built-in extension commands (e.g., `/llama`), user extensions, prompt templates, and skills (`source: "extension" | "prompt" | "skill"`).
- **Dispatch:** Native actions (`/compact` -> `compact` RPC) and prompt/extension commands dispatched directly through `prompt` RPC.

---

## 7. Error Handling & Bounds

- Missing `pi` or `node`, invalid package manifest, or missing provider credentials degrade calmly with clear setup guidance in Settings and Composer.
- Dense/oversized frames are recovered via `PiRuntime::recover_structural_frame` (`dense.rs`) without crashing the session.
- Output bounded at `MAX_TOOL_OUTPUT_BYTES = 65_536` with secret redaction; image blocks capped at 4 per tool result and `IMAGE_BASE64_MAX`; models capped at `MODEL_ENTRIES` / `MODEL_BYTES`.

---

## 8. Gaps Addressed in This Integration

1. Parse `reasoning: bool` + `thinkingLevelMap` on `ModelSummary` in `crates/sage-binding-pi/src/translator/payload.rs` and compute exact per-model `effort_levels` in `crates/sage-binding-pi/src/probe.rs`, wiring `launch_effort_option` + `--thinking <level>` launch binding and post-open/post-`set_model` thinking rediscovery so effort selection works on cold new chats, reopened chats, and model switches.
2. Filter panel-only commands (`/session`, `/mcp`) out of composer text dispatch, look up Pi commands by harness ID (`pi`), and show clear `pi` + `/login` setup guidance in the model menu when `get_available_models` returns `[]`.
3. Enforce Read-only blocking for `powershell` alongside `bash`, and project tool calls, file reads/searches, admitted tool images, and `todo` plan entries into the unified GPUI turn timeline and Overview `Tasks` stepper.
