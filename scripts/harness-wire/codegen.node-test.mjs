import assert from "node:assert/strict";
import test from "node:test";

import {
  extractClaudeKinds,
  extractCodexKinds,
  extractPiKinds,
  generateClaudeModule,
  generateCodexModule,
  generatePiModule,
  toPascalCase,
} from "./codegen.mjs";

test("toPascalCase converts camelCase, snake_case, and slash paths cleanly", () => {
  assert.equal(toPascalCase("turn/plan/updated"), "TurnPlanUpdated");
  assert.equal(toPascalCase("bash_execution_update"), "BashExecutionUpdate");
  assert.equal(toPascalCase("setStatus"), "SetStatus");
  assert.equal(toPascalCase("set_editor_text"), "SetEditorText");
  assert.equal(
    toPascalCase("mcpServer/oauthLogin/completed"),
    "McpServerOauthLoginCompleted",
  );
});

test("extractCodexKinds splits notifications, thread items, and server requests", () => {
  const kinds = extractCodexKinds({
    harness: "codex",
    version: "0.167.1",
    in: {
      "notify:turn/started": [],
      "notify:item/started:fileChange": [],
      "notify:item/completed:imageGeneration": [],
      "request:item/permissions/requestApproval": [],
      "result:turn/start": [],
    },
  });
  assert.deepEqual(kinds.notifications, [
    "item/completed",
    "item/started",
    "turn/started",
  ]);
  assert.deepEqual(kinds.threadItems, ["fileChange", "imageGeneration"]);
  assert.deepEqual(kinds.serverRequests, ["item/permissions/requestApproval"]);
  const rust = generateCodexModule({
    harness: "codex",
    version: "0.167.1",
    in: {
      "notify:turn/started": [],
      "notify:item/started:fileChange": [],
      "request:item/permissions/requestApproval": [],
    },
  });
  assert.match(rust, /pub const CODEX_CONTRACT_VERSION: &str = "0\.167\.1";/);
  assert.match(rust, /pub enum CodexThreadItemKind/);
  assert.match(rust, /FileChange => "fileChange",/);
});

test("extractClaudeKinds and extractPiKinds produce exhaustive Rust modules", () => {
  const claude = extractClaudeKinds({
    harness: "claude",
    version: "2.1.332",
    in: {
      assistant: [],
      "system/background_tasks_changed": [],
      "control_request/can_use_tool": [],
      "stream_event/content_block_start/server_tool_use": [],
    },
  });
  assert.deepEqual(claude.inboundTypes, [
    "assistant",
    "control_request",
    "stream_event",
    "system",
  ]);
  assert.deepEqual(claude.systemSubtypes, ["background_tasks_changed"]);
  assert.deepEqual(claude.controlRequests, ["can_use_tool"]);
  assert.deepEqual(claude.contentBlocks, ["server_tool_use"]);
  assert.match(
    generateClaudeModule({
      harness: "claude",
      version: "2.1.332",
      in: { "system/background_tasks_changed": [] },
    }),
    /BackgroundTasksChanged => "background_tasks_changed",/,
  );

  const pi = extractPiKinds({
    harness: "pi",
    version: "1.5.0",
    in: {
      agent_start: [],
      bash_execution_update: [],
      "message_update/thinking_delta": [],
      "request:setStatus": [],
      "response/prompt": [],
    },
  });
  assert.deepEqual(pi.eventKinds, [
    "agent_start",
    "bash_execution_update",
    "message_update",
  ]);
  assert.deepEqual(pi.assistantEvents, ["thinking_delta"]);
  assert.deepEqual(pi.uiMethods, ["setStatus"]);
  assert.match(
    generatePiModule({
      harness: "pi",
      version: "1.5.0",
      in: { bash_execution_update: [], "request:setStatus": [] },
    }),
    /BashExecutionUpdate => "bash_execution_update",/,
  );
});
