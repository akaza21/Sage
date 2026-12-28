# Harness Surface Spec: Codex (`codex-app-server`)

- **Harness ID:** `codex`
- **Binding ID:** `codex-app-server` (`crates/sage-binding-codex`)
- **Latest Checked CLI / Protocol Surface:** `codex-cli 0.177.3` (`@openai/codex@0.177.3`), checked against repo wire contract `0.167.1` and the tested version in `codex_compatibility.rs`
- **Transport:** Out-of-process JSON-RPC 2.0 over stdio (`codex app-server`)
- **Owner:** Rust backend (`sage-binding-codex`, `sage-acp-core`, `sage-acp-protocol`, `sage-acp-runtime`, `sage-acp-service`, `sage-acp-store`) -> `sage-ui-model` -> `apps/sage-gpui`

---

## 1. Discovery, Admission & Process Containment

- **Discovery (`sage-harness-catalog`):** Locates `codex` (`codex.exe`, or on Windows the `codex.cmd` that npm, pnpm, yarn or Volta made, whose `codex.js` Sage starts with Node) and parses `codex --version`.
- **Admission & Build Characterisation (`crates/sage-binding-codex`, `crates/sage-acp-protocol/src/codex_compatibility.rs`):**
  - Verifies executable canonical path, SHA-256, byte length, and `initialize` identity (`userAgent`, `codexHome`, platform fields).
  - Versions up to the tested one are `Characterised`; newer builds on the `0.x` line degrade gracefully or admit observed capabilities (`NewerThanTested`) without hard-failing when compatible.
  - Updated for `0.177.3` compatibility (`0.167.1 -> 0.177.3` schema diff verified: zero breaking changes to the 19 `ThreadItem` variants; additive `thread/sample/textDelta`, `thread/search/partial`, `account/securitySetup/read`, `modelProvider/*`).
- **Process Containment:** Both live sessions and short-lived `codex app-server` discovery/usage probes (`discovery/probe.rs`) run inside `ProcessTree` (Windows Job Object) / `ProcessGroup` (Unix) with strict `cleanup_end` deadline and zero-orphan verification (`MAX_UNRESOLVED = 4`).

---

## 2. Wire Protocol Surface (`codex app-server` JSON-RPC 2.0)

### 2.1 Client -> Server Requests

| Method | Sage Trigger | Unified Backend / UI Target |
|---|---|---|
| `initialize` (`capabilities.experimentalApi: true`) + `initialized` | Session & probe startup | Negotiates `CapabilitySnapshotV1` (models, compact, review, goal, fork) |
| `account/read`, `account/login/start`, `account/logout` | Auth health & Settings | Sign-in state (`ChatGPT` / API key / signed out) & login flow |
| `account/rateLimits/read` | Startup/background quota probe (`discovery/usage_probe.rs`) & `AcpService::read_usage_with_rpc` | `RateLimits` -> `UsageSnapshot` (`5-hour` primary 300m, `Weekly` secondary 10080m, plan type e.g. `Plus`) -> `UsageCell` -> SQLite -> GPUI Codex split-arc ring & headerless popover |
| `model/list` (paginated) | Model discovery (`discovery/probe.rs`) | `ModelOption[]` with `supportedReasoningEfforts` (`low`, `medium`, `high`, `xhigh`, `max`, `ultra`, `persistent`) |
| `skills/list` (`cwds: [project_root]`, `forceReload`) | Session ready & `skills/changed` | `CommandState` (`CommandDispatch::Skill { path }`) + built-in commands (`/compact`, `/review`, `/status`, `/mcp`) |
| `thread/start`, `thread/resume`, `thread/fork`, `thread/read`, `thread/rollback`, `thread/compact/start`, `thread/unsubscribe` | Session lifecycle, child transcript read (`NativeRead::ChildTurns`), fork, undo, compact | Unified session/turn projection & child subagent transcripts |
| `turn/start`, `turn/steer`, `turn/interrupt` | Prompt submit, active-turn steer, Stop | Live turn streaming & clean cancellation |
| `review/start` | `/review` slash command | Native Codex review flow |
| `thread/goal/{get,set,clear}` | Goal controls | Session goal tracking |
| `mcpServerStatus/list` | Settings > Harnesses > Configure | MCP servers of the running chat: state, tools, error, sign-in |
| `thread/backgroundTerminals/{list,terminate,clean}` | Background terminals (`AcpService::background_terminals`) | Overview `Background Tasks` list & Stop actions |

### 2.2 Server -> Client Notifications & Server Requests

| Notification / Request | Binding Handler (`incoming/`) | Unified Protocol / Store (`sage-acp-*`) | UI Projection (`sage-ui-model` / `sage-gpui`) |
|---|---|---|---|
| `turn/started`, `turn/completed` | `notifications.rs`, `turn_terminal.rs` | `TurnState` (`Running` / `Completed` / `Failed` / `Cancelled`) | Chat turn lifecycle & sidebar urgency bucket (`Working` -> `Ready to review`) |
| `item/started`, `item/completed` | `notifications/items.rs`, `incoming/items.rs` | Normalized `NormalizedPayload` for all 19 `ThreadItem` kinds | Unified collapsible tool-turn timeline |
| `item/agentMessage/delta` | `deltas.rs` | Streaming `NormalizedPayload::Text` | Live streaming markdown |
| `item/reasoning/summaryTextDelta`, `item/reasoning/summaryPartAdded` | `deltas.rs` | Streaming `NormalizedPayload::ThoughtSummary` (`item/reasoning/textDelta` raw reasoning intentionally dropped per privacy contract) | Collapsible `Thought for Xs` block |
| `item/commandExecution/outputDelta` | `deltas.rs` | Bounded streaming command output (`retain_command_output`) | Live expanding command output in `Ran N commands` |
| `item/mcpToolCall/progress` | `mcp_progress.rs` | Progress update on active MCP tool call | Live status in `Called N tools` |
| `item/plan/delta`, `turn/plan/updated` | `deltas.rs`, `plan.rs` | `NormalizedPayload::Plan` + `NormalizedPlanEntry[]` | Overview vertical `Tasks` stepper |
| `account/rateLimits/updated` | `notifications.rs`, `rate_limits.rs` | `IngressDisposition::UsageUpdated(bucket)` -> `UsageCell` -> SQLite | Live Codex split-arc ring & popover update |
| `account/updated` | `notifications.rs` | Resets stale usage cache on auth mode switch | Clean quota refresh |
| `thread/tokenUsage/updated` | `notifications.rs` | `IncomingEvent::Usage` (context window fill) + `TurnSpendReport` | Composer context ring % & spend ledger |
| `thread/compacted` | `compaction.rs` | Context compaction item & updated token count | Compaction indicator |
| `thread/name/updated` | `session.rs` | Auto-generated chat title | Sidebar row title & header |
| `skills/changed` | `notifications.rs`, `state/skills.rs` | Marks skills dirty and triggers `skills/list` reload | Live `/` slash-command popover update |
| `hook/started`, `hook/completed` | `hooks.rs` | `SessionActivity` (`hook`) | Overview activity |
| `item/autoApprovalReview/completed` | `approval_review.rs` | One tool item per approved, denied or timed-out review: what it was about and its risk, without Codex's own reasoning. The `guardianWarning` that repeats the same decision is dropped, other `guardianWarning` messages stay notices | One line in the turn |
| `item/*/requestApproval` (`item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/tool/requestUserInput`, `mcpServer/elicitation/request`) | `incoming/requests.rs` | `ServerRequest` -> `NeedsInput` rail status | Inline approval / question prompt & `Needs input` sidebar bucket |
| `error`, `warning`, `guardianWarning`, `configWarning`, `deprecationNotice`, `model/rerouted`, `modelProvider/authRecovery*` | `notifications.rs`, `notices.rs` | `Error` payload (with `willRetry`) & `SessionNotice` | Calm inline error/notice cards |
| `thread/sample/textDelta`, `thread/search/partial` (`0.177.3` additive) | `notifications.rs` | Safely absorbed as non-fatal notifications without poisoning the lane | Forward-compatible zero-error ingestion |

---

## 3. All 19 `ThreadItem` Variants -> Unified GPUI Turn Buckets

Verified against `codex app-server generate-json-schema` for `0.177.3` and `crates/sage-binding-codex/src/incoming/items.rs`:

| `ThreadItem.type` | `ToolCategory` / Payload | Unified GPUI Turn Bucket |
|---|---|---|
| `userMessage` | Absorbed (owned by user turn record) | User message bubble |
| `agentMessage` | `NormalizedPayload::Text` (strips internal browser directives) | Assistant markdown response |
| `reasoning` | `NormalizedPayload::ThoughtSummary` (from `summary[]`) | **Thinking** (`Thought for Xs`, collapsible) |
| `commandExecution` (ordinary shell) | `ToolCategory::Execute` (`command`, `cwd`, `exit_code`, bounded `aggregatedOutput`) | **Commands** (`Ran N commands`) |
| `commandExecution` (`commandActions` classified as `read` / `search` / `listFiles`) | `ToolCategory::Read` / `ToolCategory::Search` (mapped `SafeResourceLocation`) | **File reads & searches** (`Read N files, searched workspace`, clickable paths peeking right pane) |
| `fileChange` (terminal) | `NormalizedPayload::FileChange` (`file_change.rs`, diffs mapped through `ResourceMapper`) | **File edits summary** (bounded per-chat file list -> opens per-file Diff tab) |
| `imageView` | `ToolCategory::ImageView` + mapped `SafeResourceLocation` (`path`) | **Viewed images** (`Viewed N images`, horizontal filmstrip of real thumbnails + Lightbox) |
| `imageGeneration` | `NormalizedPayload::Image` (admitted data URL) or `ToolCategory::ImageView` (`savedPath`) | **Viewed images** filmstrip + Lightbox |
| `mcpToolCall` | `ToolCategory::Mcp` | **Tool calls** (`Called N tools`) |
| `webSearch` | `ToolCategory::WebSearch` | **Tool calls** (`Called N tools`) |
| `dynamicToolCall` (`sage_browser` browse alias -> `Fetch`, others -> `Other`) | `ToolCategory::Fetch` / `ToolCategory::Other` | **Tool calls** (`Called N tools`) |
| `collabAgentToolCall`, `subAgentActivity` | `NormalizedPayload::Collaboration` (`ChildThreadItem`) | **Subagent turns** (inline row with Codex blossom, role, duration; clicking fetches full read-only child transcript via `AcpService::read_child_transcript` -> `NativeRead::ChildTurns` covering 10 normalized child item types in `incoming/notifications/child_thread.rs`) |
| `plan` | `NormalizedPayload::Plan` | Plan card with **Implement plan** |
| `contextCompaction` | Compaction lifecycle item | Compaction indicator |
| `enteredReviewMode`, `exitedReviewMode`, `sleep`, `functionCallOutput`, `hookPrompt`, unknown future kinds | `runtime_rows.rs` / `other_item` (`ToolCategory::Other`) | **Tool calls** (`Called N tools`), bounded & sanitized |

---

## 4. Models, Effort Levels & Access Modes

- **Live Models (`0.177.3` `model/list`):** `gpt-6.3-astra` (default, efforts `low`..`persistent`), `gpt-6.2-sol`, `gpt-6.2-astra`, `gpt-6.1-terra`, `gpt-6.1-sol`, `gpt-6-astra`, `gpt-6-sol`, `gpt-6-luna`, `gpt-5.6-luna`.
- **Effort Levels:** Projected directly from each model's `supportedReasoningEfforts` via `sage_binding_codex::launch_effort_option` and `SessionConfig` into composer's cascading `Effort >` submenu.
- **Access Modes:** Maps `SessionAccessMode` to Codex `approvalPolicy` + `sandboxPolicy` (`read-only`, `workspace-write`, `danger-full-access`) through `sage-acp-service::service::registry::access`.
- **Plan:** The composer's Plan switch sends `collaborationMode` `plan` with approval `on-request` and `read-only`. Codex keeps that mode on the thread, also after a resume, so the next message without the switch names `default`. A Codex without a known turn policy only gets `Read-only`. The finished plan shows as a plan card. **Implement plan** shows on the latest turn while the chat is idle: it turns the switch off and sends the plan once in the chat's own access mode. Sage saves which chats are planning, for every agent, so a restart doesn't turn the switch off.
- **Read-only and Plan:** Both send approval `on-request` with `read-only`, so Codex asks before anything that sandbox doesn't allow. With `never`, Codex on Windows without its own sandbox refuses every command, reading a file included. There it now asks before each command. A Codex without a known turn policy still gets `never`.
- **Windows without a Codex sandbox:** Codex refuses every edit in `workspace-write` with approval `never` when neither `[windows] sandbox` nor a sandbox feature is set in its `config.toml`. Sage then says so in the access menu and once in the chat, and changes no Codex setting. The sentence in the chat shows only while the chat is in that mode and Codex still refuses.
- **Asking modes:** `Supervised` sends `untrusted` with `read-only`, `Auto-accept edits` sends `on-request` with `workspace-write`, and `Auto` adds Codex's own `auto_review` reviewer to that. Every turn names its reviewer, because Codex keeps the last one. `Full access` sends the `granular` approval policy with only `mcp_elicitations` on, as T3 Code does, because `never` refuses an MCP server's questions before Sage sees them. Sage then runs MCP tools without asking, shows the questions a server asks, and declines a command that Codex itself thinks is dangerous, as Codex does under `never`. `CODEX_ASK_NATIVE_APPROVAL_PROVEN` turns all three on. Without a Codex sandbox on Windows, Codex asks before every edit in `Auto-accept edits` instead of refusing it. Sage then accepts an edit itself when every file is inside the project, no link leads elsewhere, and none is in `.git`, `.codex` or `.agents`. It shows all other edits and every command.
- **Modes an administrator forbids:** With the model list, Sage also reads Codex's managed rules (`configRequirements/read`) and doesn't list a mode Codex would refuse. `Read-only` goes only when `Supervised` stays, which is then the default. Until that list has arrived, Codex refuses such a turn itself, with the reason.
- **The first start with the asking modes:** It sets every Codex chat that had already saved one of them to `Read-only`, once, so only a later choice counts. If that step fails, Sage still opens, hides the three modes and treats those chats as `Read-only` for that run, and tries again at the next start. A request for a Codex child agent with `Auto-accept edits` or `Auto` is refused at once, with the reason, before any start question. `Auto` doesn't carry over when a chat moves to Codex: it becomes `Workspace edits`, with a notice.
- **Questions while Codex works:** With `request_user_input_async` Codex sends no server request. It sends an `agentMessage` item that carries `questions` and goes on working. Sage shows them on the same question card (`incoming/requests/user_input.rs`) and sends the answer with `turn/steer` in Codex's own `<send_user_message_question_reply>` form. Dismiss tells Codex that the question was skipped. When the turn completes first, the card stays, also after a restart, and the thread needs input: the answer then goes out as the next message, with the question above it. Any other message, a change of agent, or Dismiss closes it, and Stop withdraws it. A question with a secret field or a link still closes with its turn.
- **Approval cards:** A command card shows the exact script, its folder and any network host, and says so when Codex has no sandbox here. A file card lists each file to create, edit, move or delete, with the lines that change. A permission card lists each folder and the network. A question about a tool of an MCP server lists the values it gets, with Allow and Deny. When Codex gives a reason, such as a retry without the sandbox, the card shows it. A request Sage can't show exactly, its folder included, or that contains a hidden part such as a password, says so and preselects Deny. A question from one of Codex's helper agents shows on the chat's card and says so, while the chat's own turn runs. When that turn ends first, the question is withdrawn and declined. A question from a helper Sage doesn't know is declined, and the chat goes on. "Don't ask again this session" covers only the same command or files, also for a helper agent. Codex also offers to always allow similar commands. Sage doesn't show that choice, because it writes a lasting rule into the person's Codex folder: Codex then runs matching commands in every project and every access mode, outside its sandbox and without a question. Rules already saved there stay as they are.

---

## 5. Provider Usage & Quota

- **Live Response (`0.177.3` `account/rateLimits/read`):**
  - `ordinaryUsageAllowed: bool`, `rateLimits` (`limitId: "codex"`, `planType: "plus"`, `primary: { usedPercent, windowDurationMins: 300, resetsAt }`, `secondary: { usedPercent, windowDurationMins: 10080, resetsAt }`), plus optional `rateLimitsByLimitId` map for scoped buckets.
- **Mapping:** `RateLimits::read` -> `UsageSnapshot` (`5-hour` = 300m, `Weekly` = 10080m, `plan: "Plus"`). Updated live via `account/rateLimits/updated` notifications and persisted via `quota_observer`.
- **Degradation:** Signed-out (`CodexAccountSnapshot::SignedOut`) skips `account/rateLimits/read` and surfaces calm "Sign in to Codex (`codex login`)" state in the headerless popover.

---

## 6. Slash Commands (`/`)

- **Pre-session & Live Catalog:**
  - Pre-session (cold chat): persisted project skills (from previous `skills/list` loads) + Sage built-in commands (`/changes`, `/plan`, `/new`, etc.); curated table `crates/sage-binding-codex/src/known_commands.json` holds native controls (`/compact`, `/review`, `/status`, `/mcp`) whose session-dependent entries stay hidden from the cold draft list and appear once a session is warm (panel-only entries `/status` and `/mcp` are filtered from composer text dispatch until dedicated panel UI is wired).
  - Dynamic skills: fetched via `skills/list` for the active project root (`CommandSource::Skill`, `CommandDispatch::Skill { path }`), auto-reloaded on `skills/changed`.
- **Dispatch:** Selecting a skill sends structured skill input (`CodexAdapter::skill_input`, waiting briefly for async `skills/list` on cold sessions before sending); selecting or typing `/compact` or `/review` invokes native `SessionAction` RPCs (Sage's local Changes lens uses `/changes` so bare `/review` reaches Codex natively).

---

## 7. Error Handling & Bounds

- Process exit, RPC timeout, framing error, oversized response, or binary drift fails cleanly without panicking or losing composer drafts.
- `thread/status/changed` `systemError` surfaces actionable retry text without hanging a pending turn.
- Bounded output (`retain_command_output`), bounded command/item/skill lists, bounded child transcript pages (`ChildTranscriptSnapshot::within_bounds()` -> `ChildTranscriptRead::TooLarge` rather than OOM).

---

## 8. Gaps Addressed in This Integration

1. Add `0.177.3` awareness and clean absorption of additive `0.177.3` notifications (`thread/sample/textDelta`, `thread/search/partial`) without false `record_unprojected` warnings on those notifications.
2. Wire `apps/sage-gpui` runtime to call `CodexBindingRegistration` usage probe + live coalesced `QuotaUpdated` events from `account/rateLimits/updated` (with sparse field-by-field merge preserving Weekly & plan fields) so Codex's real `5-hour` and `Weekly` windows drive the left-rail split-arc ring and headerless compact popover.
3. Expose persisted Codex skills by harness ID (`codex`) alongside live `skills/list` and native `/compact`/`/review` entries once warm, filter panel-only commands (`/status`, `/mcp`) from text dispatch, keep bare `/review` unshadowed, and preserve queued Plan mode and failed drafts cleanly.
4. Project `ToolCategory::ImageView` (`imageView` & `imageGeneration` checking `failure`/`savedPath` and raw base64) into the unified `Viewed images` horizontal thumbnail filmstrip + Lightbox, and wire `thread/backgroundTerminals/{list,terminate}` into Overview's `Background Tasks` section with Stop controls.
