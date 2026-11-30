import type { AcpItem, ToolPresentation } from "../../../domain/acp";
import {
  elapsedSecondsBetween,
  formatElapsedSeconds,
} from "../../../domain/duration";
import { terminalToolStates } from "./statusSemantics";
import { commandRowText } from "./toolCommandContent";
import {
  collaborationRun,
  subagentToolSummary,
  type CollaborationProjectionItem,
} from "./subagentActivity";

type ToolProjectionItem = Extract<AcpItem, { kind: "toolCall" }>;
type ToolKind = ToolPresentation["kind"];

const MAX_TOOL_ROLLUP_ITEMS = 64;
const COMPACTED = "Context automatically compacted";

export type ToolRollup = {
  kind: ToolKind | "mixed";
  /** Commands only; non-command groups use ordinary. */
  commandActivity: "ordinary" | "declaredTest";
  items: readonly ToolProjectionItem[];
};

export type PrimaryActivityItem =
  | { kind: "item"; item: AcpItem }
  | { kind: "toolRollup"; rollup: ToolRollup }
  | {
      kind: "collaborationRollup";
      items: readonly CollaborationProjectionItem[];
    };

function isToolItem(item: AcpItem): item is ToolProjectionItem {
  return item.kind === "toolCall";
}

function commandActivity(
  item: ToolProjectionItem,
): ToolRollup["commandActivity"] {
  const { presentation } = item.payload;
  return presentation.kind === "execute" ? presentation.activity : "ordinary";
}

const fileVerbs: Partial<Record<ToolKind, readonly string[]>> = {
  read: ["Reading", "Read"],
  edit: ["Editing", "Edited"],
  delete: ["Deleting", "Deleted"],
  move: ["Moving", "Moved"],
};

const clauses: Partial<Record<ToolKind, readonly string[]>> = {
  execute: ["ran a command", "ran commands"],
  imageView: ["viewed an image", "viewed images"],
};
const TOOL_CLAUSE = ["used a tool", "used tools"] as const;

/**
 * Worked-for rows are named from the tool kind the harness reported, never
 * from a command line: one shared labelling for every harness.
 */
const EDITED = ["Editing files", "Edited files"] as const;
const EXPLORED = ["Exploring files", "Explored files"] as const;
const SEARCHED = ["Searching the web", "Searched the web"] as const;
const rowLabels: Partial<Record<ToolKind, readonly [string, string]>> = {
  edit: EDITED,
  delete: EDITED,
  move: EDITED,
  read: EXPLORED,
  search: EXPLORED,
  fetch: SEARCHED,
  webSearch: SEARCHED,
};

/** Adjacent tools share a Worked-for row only within one kind family. */
const toolRowFamily = (kind: ToolKind) => rowLabels[kind] ?? kind;

/** Rows named for a family ("Edited files") open to one row per call. */
export function namesCategory(kind: ToolRollup["kind"]): boolean {
  return kind === "mixed" || kind in rowLabels;
}

function itemFile(presentation: ToolPresentation): string | null {
  const location =
    "resources" in presentation ? presentation.resources[0] : undefined;
  return location?.kind === "resource"
    ? (location.resource.relativePath.split(/[\\/]/).pop() ?? null)
    : null;
}

/** Latest live call includes waiting/unstarted calls unless the Turn ended (s6/f0526). */
export function liveToolItem(
  items: readonly ToolProjectionItem[],
  turnEnded = false,
): ToolProjectionItem | undefined {
  if (turnEnded) return undefined;
  return [...items]
    .reverse()
    .find((item) => !terminalToolStates.has(item.toolState));
}

export function liveToolProgress(
  item: ToolProjectionItem | undefined,
): string | null {
  const presentation = item?.payload.presentation;
  return presentation?.kind === "mcp" && item?.toolState === "inProgress"
    ? (presentation.progress ?? null)
    : null;
}

export function toolItemLabel(
  item: ToolProjectionItem,
  live = Boolean(liveToolItem([item])),
  tests = commandActivity(item) === "declaredTest",
): string {
  const presentation = item.payload.presentation;
  const verbs = fileVerbs[presentation.kind];
  if (verbs) {
    const file = itemFile(presentation);
    return file ? `${verbs[live ? 0 : 1]} ${file}` : presentation.label;
  }
  switch (presentation.kind) {
    case "execute": {
      const command = toolCommandLine(item);
      const verb = !live
        ? (settledVerbs[item.toolState] ?? "Ran")
        : item.toolState === "waitingForApproval"
          ? "Awaiting approval to run"
          : "Running";
      return tests
        ? `${verb} tests${command ? ` · ${command}` : ""}`
        : `${verb} ${command ?? "a command"}`;
    }
    case "imageView":
      return live ? "Viewing an image" : "Viewed an image";
    case "webSearch":
      return "Web run";
    case "mcp":
      return presentation.toolLabel;
    case "think":
      return live ? "Thinking" : "Thought";
    default:
      return presentation.label;
  }
}

/** A refused or stopped command names its outcome instead of "Ran". */
const settledVerbs: Partial<Record<ToolProjectionItem["toolState"], string>> = {
  declined: "Rejected",
  cancelled: "Cancelled",
};

/**
 * The quiet grey suffix after a one-call row's label: a non-zero exit code,
 * or a failure, refusal or stop the label itself does not already say.
 */
export function toolRollupOutcome(
  items: readonly ToolProjectionItem[],
): string | null {
  if (items.length !== 1) return null;
  const { toolState, payload } = items[0]!;
  const presentation = payload.presentation;
  if (presentation.kind === "execute") {
    if (presentation.exitCode)
      return `Exited with code ${presentation.exitCode}`;
    return toolState === "failed" ? "Failed" : null;
  }
  return toolState === "failed"
    ? "Failed"
    : toolState === "declined"
      ? "Rejected"
      : toolState === "cancelled"
        ? "Cancelled"
        : null;
}

function mixedClauses(items: readonly ToolProjectionItem[]): string {
  // Kinds that share wording (every kind without its own clause reads "used
  // a tool") count as one clause, so the summary never repeats itself.
  const counts = new Map<readonly string[] | null, number>();
  const integrations = new Set<string>();
  for (const { payload } of items) {
    const presentation = payload.presentation;
    const integration =
      presentation.kind === "mcp" ? presentation.serverLabel : null;
    if (integration) integrations.add(integration);
    const key = integration
      ? null
      : (clauses[presentation.kind] ?? TOOL_CLAUSE);
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  const names = [...integrations];
  const text = [...counts]
    .map(([forms, count]) => {
      if (forms === null)
        return names.length === 1
          ? `used ${names[0]} integration`
          : `used ${names.slice(0, -1).join(", ")} and ${names.at(-1)} integrations`;
      return forms.at(count === 1 ? -2 : -1);
    })
    .join(", ");
  return text[0].toUpperCase() + text.slice(1);
}

export function toolRollupLabel(
  kind: ToolRollup["kind"],
  items: readonly ToolProjectionItem[],
  activity: ToolRollup["commandActivity"] = "ordinary",
  turnEnded = false,
): string {
  if (kind === "subagent")
    return items.every(
      (item) =>
        item.payload.presentation.kind === "subagent" &&
        item.payload.presentation.taskLifecycle === true,
    )
      ? subagentToolSummary(items)
      : items.length === 1
        ? items[0].payload.presentation.label
        : `Ran ${items.length} subagents`;
  const tests = activity === "declaredTest";
  const current = liveToolItem(items, turnEnded);
  const first = items[0]?.payload.presentation.kind;
  const named = first && rowLabels[first];
  if (named) return named[current ? 0 : 1];
  if (items.length === 1)
    return toolItemLabel(items[0], current === items[0], tests);
  if (current) return toolItemLabel(current, true, tests);
  return tests ? `Ran tests · ${items.length} commands` : mixedClauses(items);
}

const commandRows = new Map<string, string>();

export function toolCommandLine(item: ToolProjectionItem): string | null {
  const { presentation, inputSummary } = item.payload;
  if (presentation.kind !== "execute") return null;
  const summary = presentation.summary?.trim() || inputSummary?.trim();
  if (!summary) return null;
  const cached = commandRows.get(summary);
  if (cached !== undefined) return cached;
  const candidate = commandRowText(summary);
  const command = candidate
    .slice(0, 512)
    .replace(/[\r\n\t\u2028\u2029]/g, " ")
    .trim();
  const label =
    candidate.length <= 512
      ? command
      : `${command
          .slice(0, 511)
          .replace(/[\uD800-\uDBFF]$/, "")
          .trimEnd()}…`;
  commandRows.set(summary, label);
  if (commandRows.size > 16)
    commandRows.delete(commandRows.keys().next().value!);
  return label;
}

function joinable(item: ToolProjectionItem): boolean {
  const presentation = item.payload.presentation;
  return presentation.kind !== "subagent" && presentation.label !== COMPACTED;
}

export function toolRollupState(
  items: readonly ToolProjectionItem[],
): ToolProjectionItem["toolState"] {
  const commands = items.every(
    (item) => item.payload.presentation.kind === "execute",
  );
  const states = new Set(items.map((item) => item.toolState));
  const running = states.has("inProgress");
  if (commands && running) return "inProgress";
  for (const state of ["failed", "declined", "cancelled"] as const)
    if (states.has(state)) return state;
  if (
    running ||
    (!commands && [...states].some((state) => !terminalToolStates.has(state)))
  )
    return "inProgress";
  if (states.has("waitingForApproval")) return "waitingForApproval";
  if (states.has("pending")) return "pending";
  return "completed";
}

export function toolDurationLabel(
  createdAt: number,
  terminalAt: number | null,
): string | null {
  const seconds = elapsedSecondsBetween(createdAt, terminalAt);
  if (seconds === null) return null;
  return seconds < 1 ? "<1s" : formatElapsedSeconds(seconds);
}

export function toolRollupDurationLabel(
  items: readonly ToolProjectionItem[],
): string | null {
  if (items.length === 0) return null;
  let started = Number.POSITIVE_INFINITY;
  let ended = Number.NEGATIVE_INFINITY;
  for (const item of items) {
    if (item.terminalAt === null) return null;
    started = Math.min(started, item.createdAt);
    ended = Math.max(ended, item.terminalAt);
  }
  return toolDurationLabel(started, ended);
}

export function groupPrimaryActivities(
  rawItems: readonly AcpItem[],
): readonly PrimaryActivityItem[] {
  const items = rawItems.filter(
    (e) =>
      e.kind !== "collaboration" ||
      e.payload.operation !== "wait" ||
      !!(
        e.payload.agentKey ||
        e.payload.agentKeys?.length ||
        e.payload.agentStates?.length ||
        e.payload.summary.trim() ||
        e.payload.receiverLabels.some((l) => l.trim())
      ),
  );
  const grouped: PrimaryActivityItem[] = [];
  let cursor = 0;
  while (cursor < items.length) {
    const item = items[cursor];
    const collaborators = collaborationRun(items, cursor);
    if (collaborators) {
      grouped.push({ kind: "collaborationRollup", items: collaborators });
      cursor += collaborators.length;
      continue;
    }
    if (!item || !isToolItem(item)) {
      if (item) grouped.push({ kind: "item", item });
      cursor += 1;
      continue;
    }

    // Until bindings admit callItemId, only projected toolState is
    // authoritative.
    const toolKind = item.payload.presentation.kind;
    const activity = commandActivity(item);
    const tools = [item];
    cursor += 1;
    while (tools.length < MAX_TOOL_ROLLUP_ITEMS) {
      const candidate = items[cursor];
      if (
        !candidate ||
        !isToolItem(candidate) ||
        commandActivity(candidate) !== activity ||
        !(joinable(item) && joinable(candidate)
          ? toolRowFamily(candidate.payload.presentation.kind) ===
            toolRowFamily(toolKind)
          : toolKind === "subagent" &&
            candidate.payload.presentation.kind === "subagent" &&
            candidate.payload.presentation.taskLifecycle ===
              item.payload.presentation.taskLifecycle)
      )
        break;
      tools.push(candidate);
      cursor += 1;
    }

    grouped.push({
      kind: "toolRollup",
      rollup: {
        kind: tools.some((tool) => tool.payload.presentation.kind !== toolKind)
          ? "mixed"
          : toolKind,
        commandActivity: activity,
        items: tools,
      },
    });
  }
  return grouped;
}
