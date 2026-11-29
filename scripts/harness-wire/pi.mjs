// Pi over `--mode rpc` with Sage's bridge extension (`-e <bridge/extension.mjs>`),
// matching Sage's native launch (`--no-builtin-tools --no-themes`), waiting for
// `agent_settled` rather than `agent_end` so compaction and retries settle
// cleanly. Ids follow the translator's `pi-<epoch>-<n>`.
//
// Offline unit tests verify `launch()`, `SCENARIOS`, `createBridgeResponder()`,
// and `run()` against a local stub RPC script without live credentials.
//
// To re-record live fixtures when Pi is signed in:
//   PI_CODING_AGENT_DIR=<signed-in-pi-agent-dir> node scripts/harness-wire/capture.mjs pi
// When Pi is not signed in during automated runs, prompt turns fail cleanly and
// `capture.mjs` records those scenarios under `meta.json`'s `gaps`.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { PROMPTS } from "./prompts.mjs";
import { Wire } from "./wire.mjs";

export const BRIDGE_RELATIVE_PATH =
  "src-tauri/src/acp/bindings/pi/bridge/extension.mjs";
const BRIDGE = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../src-tauri/src/acp/bindings/pi/bridge/extension.mjs",
);

export const SCENARIOS = [
  "commands",
  "shell",
  "edit",
  "image",
  "auth-fail",
  "bash-nonzero",
  "missing-read",
  "abort-tool",
  "decline",
  "compaction",
];

export const SCENARIO_PROMPTS = {
  "bash-nonzero":
    "Use your bash tool once to run `exit 7`. Wait for the failure result, then reply briefly with the exit code.",
  "missing-read":
    "Use the read tool on `definitely-missing-sage-fixture.txt`. Once it fails, reply with one short sentence saying the file is missing.",
  "abort-tool":
    "Use your bash tool to run `sleep 5 && echo finished`. Do not answer until the command completes.",
  decline:
    "Use your bash tool to run `echo should-not-run`. If the tool call is refused, explain in one sentence and stop.",
  "compaction-seed":
    "Reply with one concise paragraph listing three prime numbers (2, 3, 5) and why each is prime.",
};

export const GAPS = {
  subagent: "Pi has no built-in subagent tool",
  "plan-approve": "Pi has no plan mode",
  "plan-decline": "Pi has no plan mode",
};

export function launch({ cwd, env }) {
  return {
    command: "pi",
    args: [
      "--mode",
      "rpc",
      "--no-builtin-tools",
      "--no-themes",
      "-e",
      BRIDGE,
    ],
    cwd,
    env,
    shell: process.platform === "win32",
  };
}

// The capture's sign-in: the owner's own agent dir for a signed-in run
// (config-env.mjs).
export const CONFIG = {
  env: "PI_CODING_AGENT_DIR",
  extra: {},
};

function resolveInside(root, candidate) {
  const base = path.resolve(root);
  const resolved = path.resolve(base, String(candidate ?? ""));
  if (resolved !== base && !resolved.startsWith(`${base}${path.sep}`)) {
    return null;
  }
  return resolved;
}

export function createBridgeResponder({ cwd, scenario, wire, decisions }) {
  const staged = new Map();
  return (frame) => {
    if (frame.type !== "extension_ui_request" || !frame.id) return;
    if (frame.method === "input" && frame.title === "sage.pi.prepare.v1") {
      let prepared = {};
      try {
        prepared = JSON.parse(frame.placeholder ?? "{}");
      } catch {
        prepared = {};
      }
      const deny = scenario === "decline";
      const decision = deny ? "deny" : "allow";
      decisions.push(decision);
      if (
        !deny &&
        prepared.toolCallId &&
        (prepared.tool === "write" || prepared.tool === "edit")
      ) {
        staged.set(prepared.toolCallId, {
          tool: prepared.tool,
          args: prepared.args ?? {},
        });
      }
      wire.send(
        {
          type: "extension_ui_response",
          id: frame.id,
          value: deny ? "Sage refused: the user declined" : "approved",
        },
        { command: "permission", decision },
      );
      return;
    }
    if (frame.method === "input" && frame.title === "sage.pi.commit.v1") {
      const toolCallId = String(frame.placeholder ?? "");
      const entry = staged.get(toolCallId);
      staged.delete(toolCallId);
      if (entry && cwd) {
        const target = resolveInside(cwd, entry.args?.path);
        if (target) {
          if (entry.tool === "write" && typeof entry.args?.content === "string") {
            fs.mkdirSync(path.dirname(target), { recursive: true });
            fs.writeFileSync(target, entry.args.content, "utf8");
          } else if (
            entry.tool === "edit" &&
            typeof entry.args?.oldText === "string" &&
            typeof entry.args?.newText === "string" &&
            fs.existsSync(target)
          ) {
            const current = fs.readFileSync(target, "utf8");
            if (current.includes(entry.args.oldText)) {
              fs.writeFileSync(
                target,
                current.replace(entry.args.oldText, entry.args.newText),
                "utf8",
              );
            }
          }
        }
      }
      wire.send({
        type: "extension_ui_response",
        id: frame.id,
        value: "written",
      });
      return;
    }
    if (frame.method === "input" && frame.title === "sage.pi.withdraw.v1") {
      staged.delete(String(frame.placeholder ?? ""));
      wire.send({
        type: "extension_ui_response",
        id: frame.id,
        cancelled: true,
      });
      return;
    }
    // Other extension dialogs need an answer; fire-and-forget notices do not.
    if (["select", "confirm", "input", "editor"].includes(frame.method)) {
      wire.send({
        type: "extension_ui_response",
        id: frame.id,
        cancelled: true,
      });
    }
  };
}

export async function run(scenario, { cwd, env, image, launchSpec }) {
  const spec = launchSpec ?? launch({ cwd, env });
  const wire = new Wire(spec);
  let next = 0;
  const decisions = [];
  const command = (type, fields = {}, step) => {
    next += 1;
    const id = `pi-1-${next}`;
    wire.send({ ...fields, type, id }, step);
    return id;
  };
  const answered = (id) => (frame) =>
    frame.type === "response" && frame.id === id;
  const serve = createBridgeResponder({ cwd, scenario, wire, decisions });
  let outcome = "completed";
  let gap;
  const prompt = async (
    text,
    images = [],
    waitFor = (frame) => frame.type === "agent_settled",
  ) => {
    const id = command(
      "prompt",
      { message: text, ...(images.length ? { images } : {}) },
      { command: "prompt", text, images: images.length },
    );
    const reply = await wire.until(answered(id), { serve });
    if (reply.success === false) {
      // A host with no provider signed in cannot record a turn: say so rather
      // than commit a refusal under the scenario's name.
      if (scenario !== "auth-fail")
        gap = `the prompt was refused: ${String(reply.error).split("\n")[0]}`;
      return { reply, frame: null };
    }
    // `agent_settled`, not `agent_end`, closes a turn (retries and compaction
    // start new runs after an `agent_end`).
    const frame = await wire.until(waitFor, { serve });
    return { reply, frame };
  };
  try {
    // Sage's initialize asks for the models once the state is back.
    const state = command("get_state", {}, { command: "initialize" });
    await wire.until(answered(state), { serve, timeoutMs: 120000 });
    const models = command("get_available_models");
    await wire.until(answered(models), { serve, timeoutMs: 60000 });
    const session = command("get_state", {}, { command: "session" });
    await wire.until(answered(session), { serve });
    const commands = command("get_commands");
    await wire.until(answered(commands), { serve });
    switch (scenario) {
      case "commands":
        break;
      case "image":
        await prompt(PROMPTS.image, [
          { type: "image", data: image, mimeType: "image/png" },
        ]);
        break;
      case "auth-fail":
        await prompt(PROMPTS.hello);
        break;
      case "abort-tool": {
        const started = await prompt(
          SCENARIO_PROMPTS["abort-tool"],
          [],
          (frame) => frame.type === "tool_execution_start",
        );
        if (started.frame) {
          command("abort");
          await wire.until((frame) => frame.type === "agent_settled", {
            serve,
          });
        }
        break;
      }
      case "compaction": {
        await prompt(SCENARIO_PROMPTS["compaction-seed"]);
        if (!gap) {
          const compact = command(
            "compact",
            { customInstructions: "Keep only the key facts." },
            { command: "prompt", text: "/compact Keep only the key facts." },
          );
          const reply = await wire.until(answered(compact), { serve });
          if (reply.success === false) {
            gap = `compaction was refused: ${String(reply.error).split("\n")[0]}`;
          }
        }
        break;
      }
      case "bash-nonzero":
      case "missing-read":
      case "decline":
        await prompt(SCENARIO_PROMPTS[scenario]);
        break;
      default:
        await prompt(PROMPTS[scenario]);
    }
  } catch (error) {
    outcome = `error: ${error.message}`;
  }
  await wire.close(
    scenario === "shell" || scenario === "abort-tool" ? 6000 : 2500,
  );
  return {
    wire,
    outcome,
    gap,
    decisions,
    args: [
      "--mode",
      "rpc",
      "--no-builtin-tools",
      "--no-themes",
      "-e",
      BRIDGE_RELATIVE_PATH,
    ],
  };
}
