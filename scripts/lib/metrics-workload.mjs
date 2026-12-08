// Real workload seeding and launch_trace parsing for scripts/collect-app-metrics.mjs.
// Uses Node's built-in node:sqlite (zero extra dependencies) to seed a real
// Sage disposable profile database with a large multi-turn Chat, open File tab,
// and open Git Diff tab, without shipping any test hooks in production code.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";

const DEFAULT_CAPABILITIES_JSON = JSON.stringify({
  schemaVersion: 1,
  protocolVersion: "1",
  newSession: true,
  resumeSession: true,
  loadSession: true,
  closeSession: true,
  prompt: true,
  cancel: true,
  nativeSessionFork: false,
  activeTurnSteer: false,
  childConversationProjection: false,
  childTranscriptRead: false,
  collaborationEventProjection: false,
  multiRootExtensionSchemaId: null,
  modelCount: 1,
  configCount: 0,
});

function sha256Hex(text) {
  return createHash("sha256").update(text, "utf8").digest("hex");
}

function generateLargeTypeScriptFile() {
  const lines = [
    "// Synthetic multi-section module for realistic editor & diff rendering.",
    "export interface MetricsRecord {",
    "  readonly id: string;",
    "  readonly label: string;",
    "  readonly values: readonly number[];",
    "}",
    "",
  ];
  for (let i = 0; i < 60; i += 1) {
    lines.push(
      `export function computeSection${String(i).padStart(2, "0")}(records: readonly MetricsRecord[]): number {`,
      `  let total = ${i};`,
      "  for (const record of records) {",
      `    for (const value of record.values) total += value * ${(i % 5) + 1};`,
      "  }",
      "  return total;",
      "}",
      "",
    );
  }
  return lines.join("\n");
}

/**
 * Initializes a real Git repository in `projectDir` with a baseline commit plus
 * uncommitted edits and an untracked file so Diff and Source Control operate on
 * live repository state.
 */
export function populateGitProject(projectDir) {
  const largeFile = resolve(projectDir, "src", "large_module.ts");
  const initialLarge = generateLargeTypeScriptFile();
  writeFileSync(largeFile, initialLarge, "utf8");

  const runGit = (args) =>
    execFileSync("git", args, {
      cwd: projectDir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });

  runGit(["init", "--quiet"]);
  runGit(["config", "user.email", "metrics@example.invalid"]);
  runGit(["config", "user.name", "Sage Metrics"]);
  runGit(["config", "commit.gpgsign", "false"]);
  runGit(["add", "."]);
  runGit(["commit", "--quiet", "-m", "Seed metrics workspace"]);

  // Create real uncommitted working-tree changes for Diff & Source Control.
  const modifiedLarge = initialLarge.replace(
    "let total = 0;",
    "let total = 42; // modified for active diff & source-control workload",
  );
  writeFileSync(largeFile, modifiedLarge, "utf8");
  writeFileSync(
    resolve(projectDir, "src", "module_00.ts"),
    "export const moduleIndex = 0;\nexport const activeDiffMarker = true;\n",
    "utf8",
  );
  writeFileSync(
    resolve(projectDir, "src", "untracked_change.ts"),
    "export const untrackedStatusEntry = 'pending';\n",
    "utf8",
  );
}

/**
 * Seeds a Sage `durable/sage.db` (already created & migrated by Sage) with:
 * - A large multi-turn Chat (`turnCount` completed turns, `turnCount * 3` items)
 * - An open File tab (`src/large_module.ts`)
 * - An open Git Diff tab (`src/large_module.ts`)
 * Sets `project_layouts.active_tab_id` to the seeded large Chat.
 */
export function seedActiveWorkbenchDatabase(dbPath, { turnCount = 40 } = {}) {
  const db = new DatabaseSync(dbPath);
  try {
    db.exec("PRAGMA foreign_keys = ON;");
    const project = db.prepare("SELECT id FROM projects LIMIT 1").get();
    if (!project) {
      throw new Error(`no project row found in ${dbPath}`);
    }
    const root = db
      .prepare("SELECT id FROM project_roots WHERE project_id = ? LIMIT 1")
      .get(project.id);
    if (!root) {
      throw new Error(`no project_roots row found for project ${project.id}`);
    }

    const now = Date.now();
    const projectId = String(project.id);
    const rootId = String(root.id);
    const chatId = "metrics-large-chat-01";
    const chatTabId = "metrics-tab-chat-01";
    const fileTabId = "metrics-tab-file-01";
    const diffTabId = "metrics-tab-diff-01";
    const sessionId = "metrics-session-01";
    const bindingDigest = "a".repeat(64);
    const artifactDigest = "b".repeat(64);

    let totalItems = 0;
    let totalPayloadBytes = 0;

    db.exec("BEGIN IMMEDIATE;");
    try {
      const maxPosRow = db
        .prepare(
          "SELECT COALESCE(MAX(position), -1) AS maxPos FROM workbench_tabs WHERE project_id = ?",
        )
        .get(projectId);
      const basePos = Number(maxPosRow?.maxPos ?? -1) + 1;

      const insertTab = db.prepare(
        `INSERT INTO workbench_tabs
         (id, project_id, kind, title, position, pinned, dirty, status, metadata_json, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 0, 0, NULL, ?, ?, ?)`,
      );
      insertTab.run(
        chatTabId,
        projectId,
        "chat",
        "Large Architecture & Diff Review",
        basePos,
        "{}",
        now,
        now,
      );
      insertTab.run(
        fileTabId,
        projectId,
        "file",
        "large_module.ts",
        basePos + 1,
        JSON.stringify({
          resource: { rootId, relativePath: "src/large_module.ts" },
        }),
        now,
        now,
      );
      insertTab.run(
        diffTabId,
        projectId,
        "diff",
        "large_module.ts (Diff)",
        basePos + 2,
        JSON.stringify({
          resource: { rootId, relativePath: "src/large_module.ts" },
          repository: { rootId, relativePath: "" },
        }),
        now,
        now,
      );

      db.prepare(
        `INSERT INTO chats (id, project_id, ordinal, title, projection_revision, created_at, updated_at)
         VALUES (?, ?, 0, ?, 1, ?, ?)`,
      ).run(chatId, projectId, "Large Architecture & Diff Review", now, now);

      db.prepare(
        `INSERT INTO chat_tabs (project_id, chat_id, tab_id, attached_at)
         VALUES (?, ?, ?, ?)`,
      ).run(projectId, chatId, chatTabId, now);

      db.prepare(
        `INSERT INTO agent_sessions
         (id, project_id, chat_id, ordinal, binding_id, binding_digest, harness_version, model_id,
          external_session_id, capabilities_json, state, residency, legacy, revision,
          projection_revision, created_at, updated_at, terminal_at)
         VALUES (?, ?, ?, 0, 'codex', ?, '0.1.0', 'gpt-5', 'metrics-ext-01', ?, 'ready', 'cold', 0, 1, 1, ?, ?, NULL)`,
      ).run(
        sessionId,
        projectId,
        chatId,
        bindingDigest,
        DEFAULT_CAPABILITIES_JSON,
        now,
        now,
      );

      db.prepare(
        `INSERT INTO chat_session_heads (project_id, chat_id, session_id, installed_revision, installed_at)
         VALUES (?, ?, ?, 1, ?)`,
      ).run(projectId, chatId, sessionId, now);

      db.prepare(
        `INSERT INTO session_runtime_epochs
         (project_id, chat_id, session_id, runtime_epoch, state, artifact_digest, started_at, terminal_at, exit_kind)
         VALUES (?, ?, ?, 1, 'exited', ?, ?, ?, 'completed')`,
      ).run(projectId, chatId, sessionId, artifactDigest, now, now);

      const insertTurn = db.prepare(
        `INSERT INTO turns
         (id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id,
          state, delivery_state, revision, created_at, updated_at, terminal_at)
         VALUES (?, ?, ?, ?, 1, ?, ?, 'completed', 'correlated', 1, ?, ?, ?)`,
      );
      const insertItem = db.prepare(
        `INSERT INTO items
         (id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, origin, kind,
          lifecycle, tool_state, external_item_id, payload_json, payload_bytes, payload_digest,
          revision, created_at, updated_at, terminal_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, 'primary', ?, 'completed', NULL, ?, ?, ?, ?, 1, ?, ?, ?)`,
      );

      for (let t = 0; t < turnCount; t += 1) {
        const turnId = `metrics-turn-${String(t).padStart(3, "0")}`;
        const ts = now - (turnCount - t) * 1000;
        insertTurn.run(
          turnId,
          projectId,
          chatId,
          sessionId,
          t,
          `metrics-intent-${t}`,
          ts,
          ts + 500,
          ts + 500,
        );

        const userPayload = JSON.stringify({
          kind: "text",
          payload: {
            role: "user",
            text: `Turn ${t + 1}: Inspect src/large_module.ts section ${t % 60}, verify performance bounds, and summarize the diff impact on memory and startup latency.`,
          },
        });
        const thoughtPayload = JSON.stringify({
          kind: "thoughtSummary",
          payload: {
            text: `Reviewed src/large_module.ts computeSection${String(t % 60).padStart(2, "0")} and verified bounded iteration and zero allocations.`,
          },
        });
        const assistantPayload = JSON.stringify({
          kind: "text",
          payload: {
            role: "assistant",
            text: [
              `### Analysis for Turn ${t + 1}`,
              "",
              `Checked \`src/large_module.ts\` around \`computeSection${String(t % 60).padStart(2, "0")}\` and compared against the repository baseline:`,
              "",
              "- **Memory**: No retained closure references; arrays remain bounded.",
              "- **Diff scope**: Working-tree delta is isolated to `src/large_module.ts` and `src/module_00.ts`.",
              "",
              "```ts",
              `export function verifiedSection${t}(values: readonly number[]): number {`,
              `  return values.reduce((acc, n) => acc + n, ${t});`,
              "}",
              "```",
              "",
              "All static and runtime checks remain within the configured budgets.",
            ].join("\n"),
          },
        });

        const turnItems = [
          { kind: "text", suffix: "user", payload: userPayload },
          {
            kind: "thoughtSummary",
            suffix: "thought",
            payload: thoughtPayload,
          },
          { kind: "text", suffix: "assistant", payload: assistantPayload },
        ];
        for (let ord = 0; ord < turnItems.length; ord += 1) {
          const item = turnItems[ord];
          const bytes = Buffer.byteLength(item.payload, "utf8");
          const digest = sha256Hex(item.payload);
          const itemId = `${turnId}-${item.suffix}`;
          insertItem.run(
            itemId,
            projectId,
            chatId,
            sessionId,
            turnId,
            ord,
            item.kind,
            itemId,
            item.payload,
            bytes,
            digest,
            ts + ord * 100,
            ts + ord * 100 + 50,
            ts + ord * 100 + 50,
          );
          totalItems += 1;
          totalPayloadBytes += bytes;
        }
      }

      // Sync ACP store usage tables so invariants hold.
      db.prepare(
        `INSERT INTO acp_project_usage
         (project_id, chat_count, session_count, turn_count, item_count, fact_count, payload_bytes, revision)
         VALUES (?, 1, 1, ?, ?, 0, ?, 1)
         ON CONFLICT(project_id) DO UPDATE SET
           chat_count = chat_count + 1,
           session_count = session_count + 1,
           turn_count = turn_count + excluded.turn_count,
           item_count = item_count + excluded.item_count,
           payload_bytes = payload_bytes + excluded.payload_bytes,
           revision = revision + 1`,
      ).run(projectId, turnCount, totalItems, totalPayloadBytes);

      db.prepare(
        `INSERT INTO acp_session_usage
         (project_id, chat_id, session_id, turn_count, item_count, item_bytes, fact_count, fact_bytes, payload_bytes, revision)
         VALUES (?, ?, ?, ?, ?, ?, 0, 0, ?, 1)`,
      ).run(
        projectId,
        chatId,
        sessionId,
        turnCount,
        totalItems,
        totalPayloadBytes,
        totalPayloadBytes,
      );

      db.prepare(
        `INSERT INTO acp_store_usage
         (singleton, chat_count, session_count, turn_count, item_count, item_bytes, fact_count, fact_bytes, shared_payload_bytes, revision)
         VALUES (1, 1, 1, ?, ?, ?, 0, 0, ?, 1)
         ON CONFLICT(singleton) DO UPDATE SET
           chat_count = chat_count + 1,
           session_count = session_count + 1,
           turn_count = turn_count + excluded.turn_count,
           item_count = item_count + excluded.item_count,
           item_bytes = item_bytes + excluded.item_bytes,
           shared_payload_bytes = shared_payload_bytes + excluded.shared_payload_bytes,
           revision = revision + 1`,
      ).run(turnCount, totalItems, totalPayloadBytes, totalPayloadBytes);

      db.prepare(
        `INSERT INTO project_layouts (project_id, active_tab_id, selected_root_id, selected_relative_path, updated_at)
         VALUES (?, ?, ?, 'src/large_module.ts', ?)
         ON CONFLICT(project_id) DO UPDATE SET
           active_tab_id = excluded.active_tab_id,
           selected_root_id = excluded.selected_root_id,
           selected_relative_path = excluded.selected_relative_path,
           updated_at = excluded.updated_at`,
      ).run(projectId, chatTabId, rootId, now);

      db.exec("COMMIT;");
    } catch (error) {
      db.exec("ROLLBACK;");
      throw error;
    }
    db.exec("PRAGMA wal_checkpoint(TRUNCATE);");
    return {
      projectId,
      rootId,
      chatId,
      chatTabId,
      fileTabId,
      diffTabId,
      turnCount,
      itemCount: totalItems,
      totalPayloadBytes,
    };
  } finally {
    db.close();
  }
}

/**
 * Parses a structured Sage `launch_trace first interactive milestone` log line
 * emitted by diagnostics/debug builds (`src-tauri/src/launch_trace.rs`).
 */
export function parseLaunchTraceLine(line) {
  if (typeof line !== "string" || !line.includes("launch_trace")) {
    return null;
  }
  const readNum = (field) => {
    const match = new RegExp(`\\b${field}=(\\d+)\\b`, "u").exec(line);
    return match ? Number(match[1]) : null;
  };
  const firstPaintMs = readNum("first_paint_ms");
  const firstInteractiveMs = readNum("first_interactive_ms");
  if (firstPaintMs === null && firstInteractiveMs === null) return null;
  return {
    processAgeMs: readNum("process_age_ms"),
    setupMs: readNum("setup_ms"),
    dbReadyMs: readNum("db_ready_ms"),
    backendReadyMs: readNum("backend_ready_ms"),
    windowBuiltMs: readNum("window_built_ms"),
    navigationStartMs: readNum("navigation_start_ms"),
    firstPaintMs,
    firstInteractiveMs,
    parallelPrepMs: readNum("parallel_prep_ms"),
  };
}
