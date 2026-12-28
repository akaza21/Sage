// Sage Pi bridge v1; admitted only with Pi 1.5.0 and exact installed bytes.
// Sage writes approved files; read/grep/find/ls use Pi's own read-only built-ins.
// Pi's own bash runs a command only after Sage records the user's approval.
import {
  createBashToolDefinition,
  createReadToolDefinition,
} from "@earendil-works/pi-coding-agent";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { closeSync, openSync, readSync } from "node:fs";
const MAX_BYTES = 262144;
const REPLY_TIMEOUT_MS = 60000;
function bridgeDigest(source) {
  const file = openSync(source, "r");
  try {
    const hash = createHash("sha256");
    const buffer = Buffer.alloc(8192);
    let total = 0;
    for (;;) {
      const count = readSync(file, buffer);
      if (!count) return hash.digest("hex");
      total += count;
      if (total > MAX_BYTES)
        throw new Error("Sage bridge exceeds the byte limit");
      hash.update(buffer.subarray(0, count));
    }
  } finally {
    closeSync(file);
  }
}
// Every answer other than "approved" or "written" is Sage's reason, shown to
// the model and the user as the tool's error. It may carry the user's own
// refusal reason (at most 2048 bytes) after Sage's fixed lead.
const refusal = (answer) =>
  new Error(
    typeof answer === "string" && answer
      ? answer.slice(0, 2200)
      : "Sage did not answer the approval request",
  );
const fields = (names) =>
  Object.fromEntries(names.map((name) => [name, { type: "string" }]));
// Pi passes this same graph to later hooks and then execute(). Freeze before
// asking Sage, including nested objects: approval must describe execution.
function freezeInput(value) {
  if (value === null || typeof value !== "object") return;
  Object.freeze(value);
  for (const child of Object.values(value)) freezeInput(child);
}
// Hold only the approval transaction, never the tool execution. At most eight
// callers wait, as long as the user takes; cancellation removes their entries
// and listeners.
function approvalQueue() {
  let active = false;
  const waiting = [];
  return async (signal, operation) => {
    if (signal?.aborted) throw new Error("Cancelled");
    await new Promise((resolve, reject) => {
      const start = () => {
        signal?.removeEventListener("abort", cancel);
        resolve();
      };
      const cancel = () => {
        const index = waiting.indexOf(start);
        if (index >= 0) waiting.splice(index, 1);
        reject(new Error("Cancelled"));
      };
      if (!active) {
        active = true;
        start();
      } else if (waiting.length >= 8) {
        reject(new Error("Sage approval queue is full (8 waiting)"));
      } else {
        waiting.push(start);
        signal?.addEventListener("abort", cancel, { once: true });
      }
    });
    try {
      if (signal?.aborted) throw new Error("Cancelled");
      return await operation();
    } finally {
      const next = waiting.shift();
      if (next) next();
      else active = false;
    }
  };
}
// Resolves once Sage records the user's approval of this tool call; throws
// Sage's reason otherwise.
async function approve(toolCallId, tool, args, signal, ctx, metadata = {}) {
  if (signal?.aborted) throw new Error("Cancelled");
  const request = JSON.stringify({
    version: 1,
    toolCallId,
    tool,
    args,
    ...metadata,
  });
  if (Buffer.byteLength(request) > MAX_BYTES)
    throw new Error("Sage operation exceeds the byte limit");
  freezeInput(args);
  let approved = await ctx.ui.input("sage.pi.prepare.v1", request, { signal });
  // Pi aborts a dialog without telling Sage, so Sage settles it: an undecided
  // request is withdrawn, a recorded approval stands.
  if (approved === undefined)
    approved = await ctx.ui.input("sage.pi.withdraw.v1", toolCallId, {
      timeout: 10000,
    });
  if (signal?.aborted) throw new Error("Cancelled");
  if (approved !== "approved") throw refusal(approved);
}
export default function sageBridge(pi) {
  const queued = approvalQueue();
  const source = fileURLToPath(import.meta.url);
  pi.on("session_shutdown", (_event, ctx) => {
    ctx.ui.setStatus("sage.pi.ready.v1", undefined);
  });
  // Any model change, including an extension's pi.setModel or a virtual
  // model's switch, so Sage's model chip follows without a prompt.
  pi.on("model_select", (event, ctx) => {
    const { provider, id } = event.model;
    ctx.ui.setStatus(
      "sage.pi.model.v1",
      JSON.stringify({ version: 1, provider, id }),
    );
  });
  // Pi's echo of a user message does not say who sent it. Mark each one an
  // extension sends, by digest, so Sage shows that echo once.
  pi.on("input", (event, ctx) => {
    if (event.source !== "extension" || !event.text) return;
    const digest = createHash("sha256").update(event.text).digest("hex");
    ctx.ui.setStatus("sage.pi.user.v1", JSON.stringify({ version: 1, digest }));
  });
  const artifactTools = [
    "sage_create_artifact",
    "sage_update_artifact",
    "sage_patch_artifact",
    "sage_read_artifact",
    "sage_list_artifacts",
  ];
  const agentTools = [
    "sage_list_harnesses",
    "sage_spawn_subthread",
    "sage_message_subthread",
    "sage_list_subthreads",
    "sage_read_subthread",
    "sage_wait_subthread",
    "sage_cancel_subthread",
  ];
  // A nested call can outlive the tool that made it, so the end of that tool,
  // or of the agent run, gives the call up.
  const parents = new Map();
  const nested = new Map();
  const giveUp = (id) => {
    parents.get(id)?.abort();
    parents.delete(id);
  };
  const signalOf = (id, signal) =>
    AbortSignal.any([signal, nested.get(id)].filter(Boolean));
  pi.on("tool_execution_end", (event) => {
    giveUp(event.toolCallId);
    nested.delete(event.toolCallId);
  });
  pi.on("agent_end", () => [...parents.keys()].forEach(giveUp));
  pi.on("tool_call", async (event, ctx) => {
    const parent = event.parentToolCallId;
    if (parent) {
      if (!parents.has(parent)) parents.set(parent, new AbortController());
      nested.set(event.toolCallId, parents.get(parent).signal);
    }
    const tool = pi.getAllTools().find((tool) => tool.name === event.toolName);
    if (
      (tool?.sourceInfo?.path === source &&
        [
          "read",
          "write",
          "edit",
          "bash",
          "todo",
          ...artifactTools,
          ...agentTools,
        ].includes(event.toolName)) ||
      (["read", "grep", "find", "ls"].includes(event.toolName) &&
        tool?.sourceInfo?.path === `builtin:${event.toolName}`)
    )
      return;
    const signal = signalOf(event.toolCallId, ctx.signal);
    try {
      await queued(signal, () =>
        approve(event.toolCallId, event.toolName, event.input, signal, ctx, {
          kind: "extension",
          label: tool?.label,
        }),
      );
    } catch (error) {
      return { block: true, reason: refusal(error.message).message };
    }
  });
  // getAllTools is bound only after discovery. Register then, so a discovered
  // owner keeps its name and is gated above rather than colliding at startup.
  pi.on("session_start", (_event, ctx) => {
    const managed = [];
    const register = (definition) => {
      const owner = pi
        .getAllTools()
        .find((tool) => tool.name === definition.name);
      if (
        owner &&
        owner.sourceInfo?.path !== source &&
        owner.sourceInfo?.path !== `builtin:${definition.name}`
      )
        return;
      pi.registerTool(definition);
      managed.push(definition.name);
    };
    register(createReadToolDefinition(process.cwd()));
    for (const [name, required] of [
      ["write", ["path", "content"]],
      ["edit", ["path", "oldText", "newText"]],
    ]) {
      register({
        name,
        label: name,
        description:
          "Sage-managed operation, subject to workspace policy and approval.",
        parameters: {
          type: "object",
          properties: fields(required),
          required,
          additionalProperties: false,
        },
        async execute(toolCallId, args, given, _update, ctx) {
          const signal = signalOf(toolCallId, given);
          await queued(signal, async () => {
            await approve(toolCallId, name, args, signal, ctx);
            const result = await ctx.ui.input("sage.pi.commit.v1", toolCallId, {
              signal,
              timeout: REPLY_TIMEOUT_MS,
            });
            if (result !== "written") throw refusal(result);
          });
          return {
            content: [
              { type: "text", text: "Workspace file updated by Sage." },
            ],
            details: {},
          };
        },
      });
    }
    // Pi's bash, except that each command first needs approval. Pi's shell
    // path and command prefix settings are not applied, so the command that
    // runs is exactly the one the user approved.
    const shell = createBashToolDefinition(process.cwd());
    register({
      ...shell,
      async execute(toolCallId, args, signal, update, ctx) {
        const asking = signalOf(toolCallId, signal);
        await queued(asking, () =>
          approve(toolCallId, "bash", args, asking, ctx),
        );
        return shell.execute(toolCallId, args, signal, update, ctx);
      },
    });
    let todos = [];
    let nextTodoId = 1;
    const emitTodos = (ui) =>
      ui?.setStatus(
        "sage.pi.plan.v1",
        JSON.stringify({ version: 1, entries: todos }),
      );
    const normStatus = (s, done) =>
      ["pending", "in_progress", "completed", "failed", "skipped"].includes(s)
        ? s
        : done
          ? "completed"
          : "pending";
    register({
      name: "todo",
      label: "todo",
      description: "Manage a live step checklist shown in Sage Progress.",
      parameters: {
        type: "object",
        properties: {
          action: {
            type: "string",
            enum: ["list", "add", "toggle", "update", "set", "clear"],
          },
          id: { type: "number" },
          text: { type: "string" },
          status: {
            type: "string",
            enum: ["pending", "in_progress", "completed", "failed", "skipped"],
          },
          todos: { type: "array", items: { type: "object" } },
        },
        required: ["action"],
        additionalProperties: false,
      },
      async execute(_id, args, _sig, _upd, toolCtx) {
        const act = args?.action;
        if (act === "clear") todos = [];
        else if (
          act === "add" &&
          typeof args.text === "string" &&
          args.text.trim()
        ) {
          if (todos.length < 128)
            todos.push({
              id: nextTodoId++,
              label: args.text.trim().slice(0, 512),
              status: normStatus(args.status, false),
            });
        } else if (act === "toggle") {
          const t = todos.find((e) => e.id === args.id);
          if (t) t.status = t.status === "completed" ? "pending" : "completed";
        } else if (act === "update") {
          const t = todos.find((e) => e.id === args.id);
          if (t) {
            if (typeof args.text === "string" && args.text.trim())
              t.label = args.text.trim().slice(0, 512);
            if (args.status) t.status = normStatus(args.status, false);
          }
        } else if (act === "set" && Array.isArray(args.todos)) {
          todos = args.todos.slice(0, 128).flatMap((raw) => {
            const label = String(raw?.label ?? raw?.text ?? raw?.content ?? "")
              .trim()
              .slice(0, 512);
            return label
              ? [
                  {
                    id: nextTodoId++,
                    label,
                    status: normStatus(raw?.status, raw?.done === true),
                  },
                ]
              : [];
          });
        }
        emitTodos(toolCtx?.ui ?? ctx.ui);
        const text = todos.length
          ? todos.map((e) => `[${e.status}] ${e.id}. ${e.label}`).join("\n")
          : "No todos.";
        return {
          content: [{ type: "text", text }],
          details: {
            todos: todos.map((e) => ({
              ...e,
              text: e.label,
              done: e.status === "completed",
            })),
          },
        };
      },
    });
    pi.registerCommand?.("todos", {
      description: "Show current Sage Progress todo checklist",
      handler: async (_args, cmdCtx) => {
        const text = todos.length
          ? todos.map((e) => `[${e.status}] ${e.id}. ${e.label}`).join("\n")
          : "No todos.";
        cmdCtx?.ui?.notify?.(text, "info");
      },
    });
    if (process.env.SAGE_ARTIFACT_TOOLS === "1") {
      const invokeArtifact = async (tool, args, toolCallId, signal, ctx) => {
        if (signal?.aborted) throw new Error("Cancelled");
        const request = JSON.stringify({
          version: 1,
          toolCallId,
          tool,
          args,
        });
        if (Buffer.byteLength(request) > 600 * 1024)
          throw new Error("Sage artifact request exceeds the byte limit");
        const raw = await ctx.ui.input("sage.pi.artifact.v1", request, {
          signal,
          timeout: REPLY_TIMEOUT_MS,
        });
        if (!raw) throw new Error("Sage did not answer the artifact request");
        const parsed = JSON.parse(raw);
        if (!parsed.ok)
          throw new Error(parsed.error || "Sage artifact operation failed");
        return { content: [{ type: "text", text: parsed.text }], details: {} };
      };
      const ARTIFACT_INSTRUCTIONS =
        "Sage local Artifact tools. Prefer kind 'widget' (native GPUI JSON, <= 128 KiB) for KPI dashboards, charts, sortable tables, tabs, checklists, and composer actions. Use 'mermaid' or 'svg' for architecture, flow, sequence, ER, state, or UI diagrams instead of ASCII/Unicode boxes, and 'markdown', 'csv', 'code', 'image', 'audio', or 'video' for structured deliverables; reserve 'html' for bespoke offline JS/Canvas prototypes using --sage-* CSS tokens (--sage-bg, --sage-surface, --sage-fg, --sage-muted, --sage-border, --sage-accent, --sage-success, --sage-warning, --sage-danger, --sage-chart-1..6, --sage-radius, --sage-font-sans, --sage-font-mono). Always supply a stable kebab-case artifact_id (e.g. 'auth-flow', 'q4-dashboard') and update existing artifacts in place with sage_patch_artifact (prefer edits: [{find, replace}]) or sage_update_artifact (passing resolved_annotation_ids). Call sage_list_artifacts / sage_read_artifact to inspect IDs and user annotations.";
      const specs = [
        [
          "sage_create_artifact",
          ARTIFACT_INSTRUCTIONS,
          {
            type: "object",
            properties: {
              artifact_id: {
                type: "string",
                description:
                  "Stable kebab-case slug id (1..=64 alnum/'-'/'_', e.g. 'auth-flow'); reusing same id + kind creates vN+1.",
              },
              id: { type: "string", description: "Alias for artifact_id." },
              title: { type: "string" },
              kind: {
                type: "string",
                enum: [
                  "markdown",
                  "mermaid",
                  "svg",
                  "html",
                  "csv",
                  "code",
                  "image",
                  "audio",
                  "video",
                  "widget",
                ],
              },
              language: { type: "string" },
              content: {
                type: "string",
                description:
                  'UTF-8 artifact payload. For kind=\'widget\', pass strict JSON (<=128 KiB, deny_unknown_fields): {"title"?,"subtitle"?,"root":Node}. Nodes by "type": stack{direction?:"vertical"|"horizontal",gap?,children:[Node]}; grid{columns?:1..4,gap?,children:[Node]}; card{title?,subtitle?,children:[Node]}; tabs{default_tab?:0,tabs:[{id?,label,children:[Node]}]}; divider{}; kpi{label,value,delta?,tone?:"neutral"|"positive"|"negative"|"warning"|"accent"}; progress{label,value:0..1,tone?,detail?}; badge{label,tone?}; text{content,style?:"heading"|"body"|"muted"|"mono"}; table{columns:[str],rows:[[str]],sortable?,caption?}; chart{chart_type:"bar"|"line"|"area"|"pie",title?,height?:120..480,show_legend?,series:[{name,tone?,data:[{label,value:num}]}]} (pie<=1 series); checklist{title?,items:[{id,label,checked?,note?}]}; action_button{label,variant?:"primary"|"secondary"|"ghost",prompt}. Example: {"title":"Build","root":{"type":"stack","children":[{"type":"kpi","label":"Pass","value":"99%","tone":"positive"},{"type":"chart","chart_type":"bar","series":[{"name":"ms","data":[{"label":"Core","value":12},{"label":"UI","value":18}]}]}]}}',
              },
              summary: { type: "string" },
              actionable: { type: "boolean" },
              open: { type: "boolean" },
            },
            required: ["artifact_id", "title", "kind", "content"],
            additionalProperties: false,
          },
        ],
        [
          "sage_update_artifact",
          "Publish the next immutable version (vN+1) of an existing Sage artifact in this chat.",
          {
            type: "object",
            properties: {
              artifact_id: { type: "string" },
              id: { type: "string", description: "Alias for artifact_id." },
              content: { type: "string" },
              summary: { type: "string" },
              title: { type: "string" },
              resolved_annotation_ids: {
                type: "array",
                items: { type: "string" },
              },
              resolvedAnnotationIds: {
                type: "array",
                items: { type: "string" },
              },
            },
            required: ["artifact_id", "content"],
            additionalProperties: false,
          },
        ],
        [
          "sage_patch_artifact",
          "Incrementally patch an existing Sage artifact via edits ([{find, replace}]), find+replace, and/or append to produce vN+1.",
          {
            type: "object",
            properties: {
              artifact_id: { type: "string" },
              id: { type: "string", description: "Alias for artifact_id." },
              edits: {
                type: "array",
                items: {
                  type: "object",
                  properties: {
                    find: { type: "string" },
                    replace: { type: "string" },
                  },
                  required: ["find", "replace"],
                  additionalProperties: false,
                },
              },
              find: { type: "string" },
              replace: { type: "string" },
              append: { type: "string" },
              summary: { type: "string" },
              title: { type: "string" },
              resolved_annotation_ids: {
                type: "array",
                items: { type: "string" },
              },
              resolvedAnnotationIds: {
                type: "array",
                items: { type: "string" },
              },
            },
            required: ["artifact_id"],
            additionalProperties: false,
          },
        ],
        [
          "sage_read_artifact",
          "Read an artifact content, version history, and unresolved user highlight annotations.",
          {
            type: "object",
            properties: {
              artifact_id: { type: "string" },
              id: { type: "string", description: "Alias for artifact_id." },
              version: { type: "integer", minimum: 1, maximum: 200 },
            },
            required: ["artifact_id"],
            additionalProperties: false,
          },
        ],
        [
          "sage_list_artifacts",
          "List all artifacts in the current chat with ids, version numbers, and unresolved annotation counts.",
          { type: "object", properties: {}, additionalProperties: false },
        ],
      ];
      for (const [name, description, parameters] of specs) {
        register({
          name,
          label: name,
          description,
          parameters,
          execute: (toolCallId, args, signal, _u, ctx) =>
            invokeArtifact(name, args, toolCallId, signal, ctx),
        });
      }
    }
    if (process.env.SAGE_AGENTS_TOOLS === "1") {
      const invokeAgent = async (tool, args, toolCallId, signal, ctx) => {
        if (signal?.aborted) throw new Error("Cancelled");
        const request = JSON.stringify({
          version: 1,
          toolCallId,
          tool,
          args: args ?? {},
        });
        if (Buffer.byteLength(request) > 131072)
          throw new Error("Sage sub-agent request exceeds the byte limit");
        const raw = await ctx.ui.input("sage.pi.agents.v1", request, {
          signal,
          timeout: REPLY_TIMEOUT_MS,
        });
        if (!raw) throw new Error("Sage did not answer the sub-agent request");
        const parsed = JSON.parse(raw);
        if (!parsed.ok)
          throw new Error(parsed.error || "Sage sub-agent operation failed");
        return { content: [{ type: "text", text: parsed.text }], details: {} };
      };
      const agentSpecs = [
        [
          "sage_list_harnesses",
          "Inspect caller limits, admitted harnesses, models, and capabilities.",
          { type: "object", properties: {}, additionalProperties: false },
        ],
        [
          "sage_spawn_subthread",
          "Spawn a durable child sub-agent on an admitted harness. Completion wakes this chat automatically.",
          {
            type: "object",
            properties: {
              clientRequestId: {
                type: "string",
                pattern: "^[A-Za-z0-9._:-]{1,128}$",
              },
              title: { type: "string", minLength: 1, maxLength: 120 },
              prompt: { type: "string", minLength: 1, maxLength: 16384 },
              role: {
                type: "string",
                enum: [
                  "implementation",
                  "research",
                  "review",
                  "design",
                  "test",
                  "general",
                ],
              },
              harnessId: { type: "string" },
              modelId: { type: "string" },
              effort: { type: "string" },
              accessMode: {
                type: "string",
                enum: [
                  "readOnly",
                  "plan",
                  "ask",
                  "acceptEdits",
                  "workspaceWrite",
                  "auto",
                ],
              },
              workspaceMode: {
                type: "string",
                enum: ["readOnly", "shared", "worktree"],
              },
              wake: { type: "string", enum: ["always", "never"] },
            },
            required: ["title", "prompt"],
            additionalProperties: false,
          },
        ],
        [
          "sage_message_subthread",
          "Send a follow-up prompt to an owned sub-agent via auto, steer, or queue delivery.",
          {
            type: "object",
            properties: {
              clientRequestId: {
                type: "string",
                pattern: "^[A-Za-z0-9._:-]{1,128}$",
              },
              subthreadId: { type: "string" },
              prompt: { type: "string", minLength: 1, maxLength: 16384 },
              delivery: { type: "string", enum: ["auto", "steer", "queue"] },
            },
            required: ["subthreadId", "prompt"],
            additionalProperties: false,
          },
        ],
        [
          "sage_list_subthreads",
          "List child sub-agents owned by this chat.",
          {
            type: "object",
            properties: {
              filter: { type: "string", enum: ["active", "all"] },
            },
            additionalProperties: false,
          },
        ],
        [
          "sage_read_subthread",
          "Read bounded answer, paged events, changed files, and artifacts of an owned sub-agent.",
          {
            type: "object",
            properties: {
              subthreadId: { type: "string" },
              cursor: { type: ["string", "null"] },
              maxBytes: { type: "integer", minimum: 1024, maximum: 32768 },
              include: {
                type: "array",
                items: {
                  type: "string",
                  enum: ["answer", "events", "files", "artifacts"],
                },
              },
            },
            required: ["subthreadId"],
            additionalProperties: false,
          },
        ],
        [
          "sage_wait_subthread",
          "Block up to 30s until child sub-agents settle or need attention. Prefer automatic completion wakes over waiting.",
          {
            type: "object",
            properties: {
              subthreadIds: { type: "array", items: { type: "string" } },
              waitFor: { type: "string", enum: ["any", "all"] },
              until: { type: "string", enum: ["settled", "attention"] },
              timeoutSecs: { type: "integer", minimum: 1, maximum: 30 },
            },
            additionalProperties: false,
          },
        ],
        [
          "sage_cancel_subthread",
          "Cancel an active owned sub-agent (and descendants by default).",
          {
            type: "object",
            properties: {
              clientRequestId: {
                type: "string",
                pattern: "^[A-Za-z0-9._:-]{1,128}$",
              },
              subthreadId: { type: "string" },
              cascade: { type: "boolean" },
            },
            required: ["subthreadId"],
            additionalProperties: false,
          },
        ],
      ];
      for (const [name, description, parameters] of agentSpecs) {
        register({
          name,
          label: name,
          description,
          parameters,
          execute: (toolCallId, args, signal, _u, ctx) =>
            invokeAgent(name, args, toolCallId, signal, ctx),
        });
      }
    }
    // Pi retains inactive built-in registry entries. Replacing one at runtime
    // does not activate it, so include our managed tools explicitly.
    pi.setActiveTools([...new Set([...pi.getActiveTools(), ...managed])]);
    ctx.ui.setStatus(
      "sage.pi.ready.v1",
      JSON.stringify({
        version: 1,
        digest: bridgeDigest(source),
      }),
    );
  });
}
