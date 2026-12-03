import type { AcpChatPage, AcpItem } from "../domain/acpProjection";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import type { AgentDiffRef } from "../domain/agentDiff";
import type { ResourceRef } from "../domain/workbench";
import { resourceKey } from "../domain/resourceIdentity";
import {
  projectAgentEditSummary,
  projectChangeResource,
} from "../features/chat/acp/agentEditSummary";
import {
  MAX_RECENT_RESOURCE_ITEMS,
  MAX_RESOURCE_ENTRIES,
  recentResourceTurns,
} from "./agentArtifactTabPresentation";

export type TaskOutput = {
  label: string;
  owner: AgentArtifactOwner;
  resource: ResourceRef;
  target: "file" | "diff";
  diffRef?: AgentDiffRef;
};

export type TaskChange = TaskOutput & {
  operation: "created" | "updated" | "deleted" | "renamed" | "unknown";
  additions: number | null;
  deletions: number | null;
};

export type TaskPullRequest = { label: string; url: string };

export type TaskSource = { label: string; tabId: string | null };

export type TaskProgressStatus =
  "completed" | "inProgress" | "pending" | "failed";

export type TaskProgressStep = {
  id: string;
  label: string;
  status: TaskProgressStatus;
  turnId?: string;
  activeIndex: number;
};

export type TaskProgressSummary = {
  steps: readonly TaskProgressStep[];
  completedCount: number;
  totalCount: number;
  currentStepNumber: number;
  allCompleted: boolean;
  hasFailed: boolean;
};

export type TaskSessionContext = {
  bindingId: string | null;
  modelId: string | null;
  tools: readonly string[];
};

export const MAX_PROGRESS_STEPS = 100;
const MAX_PR_LINKS = 16;
const MAX_SESSION_TOOLS = 12;
const GITHUB_PR_RE = /https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)/g;

const EMPTY_PROGRESS: TaskProgressSummary = {
  steps: [],
  completedCount: 0,
  totalCount: 0,
  currentStepNumber: 0,
  allCompleted: false,
  hasFailed: false,
};

const EMPTY_SESSION_CONTEXT: TaskSessionContext = {
  bindingId: null,
  modelId: null,
  tools: [],
};

type PlanEntryState = Extract<
  AcpItem,
  { kind: "plan" }
>["payload"]["entries"][number]["state"];

function normalizeProgressStatus(state: PlanEntryState): TaskProgressStatus {
  if (state === "completed" || state === "skipped") return "completed";
  if (state === "inProgress") return "inProgress";
  if (state === "failed") return "failed";
  return "pending";
}

function httpHost(value: string): string | null {
  if (value.length > 2048) return null;
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:"
      ? url.host
      : null;
  } catch {
    return null;
  }
}

function collectPullRequests(
  text: string | null | undefined,
  prs: Map<string, TaskPullRequest>,
) {
  if (!text || prs.size >= MAX_PR_LINKS) return;
  for (const match of text.matchAll(GITHUB_PR_RE)) {
    const url = `https://github.com/${match[1]}/pull/${match[2]}`;
    if (!prs.has(url)) {
      prs.set(url, { label: `${match[1]}#${match[2]}`, url });
      if (prs.size >= MAX_PR_LINKS) break;
    }
  }
}

/**
 * Projects the active chat's latest unified ACP plan checklist, bounded to
 * `MAX_PROGRESS_STEPS`. Strictly harness-agnostic: works identically across
 * every harness that emits ACP `plan` items.
 */
export function projectTaskProgress(
  page: AcpChatPage | null,
  chatId: string | null,
): TaskProgressSummary {
  if (!page || page.chatId !== chatId) return EMPTY_PROGRESS;
  const turns = recentResourceTurns(page);
  const activeSessionId = page.currentSessionId ?? page.turns.at(-1)?.sessionId;
  type PlanSnapshot = {
    turnId: string;
    itemId: string;
    entries: readonly { label: string; state: PlanEntryState }[];
  };
  let latestPlan: PlanSnapshot | null = null;
  let fallbackPlan: PlanSnapshot | null = null;
  const stepTurnByLabel = new Map<string, string>();
  const stepStateByLabel = new Map<string, TaskProgressStatus>();

  for (const turn of turns) {
    const inActiveSession =
      !activeSessionId || turn.sessionId === activeSessionId;
    for (const item of turn.items) {
      if (item.kind !== "plan" || item.payload.entries.length === 0) continue;
      const snapshot = {
        turnId: turn.id,
        itemId: item.id,
        entries: item.payload.entries,
      };
      if (inActiveSession) {
        latestPlan = snapshot;
        for (const entry of item.payload.entries.slice(0, MAX_PROGRESS_STEPS)) {
          const key = entry.label.trim().toLowerCase();
          if (!key) continue;
          const status = normalizeProgressStatus(entry.state);
          const prev = stepStateByLabel.get(key);
          if (!stepTurnByLabel.has(key) || (prev && prev !== status)) {
            stepTurnByLabel.set(key, turn.id);
          }
          stepStateByLabel.set(key, status);
        }
      } else {
        fallbackPlan = snapshot;
      }
    }
  }

  const chosen = latestPlan ?? fallbackPlan;
  if (!chosen) return EMPTY_PROGRESS;
  const bounded = chosen.entries
    .slice(0, MAX_PROGRESS_STEPS)
    .filter((entry) => entry.label.trim().length > 0);
  if (bounded.length === 0) return EMPTY_PROGRESS;

  const statuses = bounded.map((entry) => normalizeProgressStatus(entry.state));
  const completedCount = statuses.filter((s) => s === "completed").length;
  const hasFailed = statuses.some((s) => s === "failed");
  const inProgressIndex = statuses.indexOf("inProgress");
  const nextUnfinishedIndex = statuses.findIndex((s) => s !== "completed");
  const activeIndex =
    inProgressIndex >= 0
      ? inProgressIndex
      : nextUnfinishedIndex >= 0
        ? nextUnfinishedIndex
        : bounded.length - 1;
  const totalCount = bounded.length;
  const allCompleted = completedCount === totalCount && !hasFailed;
  const currentStepNumber = activeIndex + 1;

  const steps: TaskProgressStep[] = bounded.map((entry, index) => {
    const trimmed = entry.label.trim();
    const key = trimmed.toLowerCase();
    return {
      id: `${chosen.itemId}:${index}`,
      label: trimmed,
      status: statuses[index]!,
      turnId: stepTurnByLabel.get(key) ?? chosen.turnId,
      activeIndex,
    };
  });

  return {
    steps,
    completedCount,
    totalCount,
    currentStepNumber,
    allCompleted,
    hasFailed,
  };
}

function addSessionTool(set: Set<string>, label: string | null | undefined) {
  if (!label || set.size >= MAX_SESSION_TOOLS) return;
  const trimmed = label.trim();
  if (trimmed) set.add(trimmed);
}

/** The chat's progress, changes, created outputs, sources, PRs and session context, for Overview. */
export function projectTaskResources(
  page: AcpChatPage | null,
  chatId: string | null,
) {
  const changes = new Map<string, TaskChange | null>();
  const sources = new Map<string, TaskSource>();
  const prs = new Map<string, TaskPullRequest>();
  if (!page || page.chatId !== chatId)
    return {
      changes: [],
      outputs: [],
      sources: [],
      prs: [],
      changesCount: 0,
      progress: EMPTY_PROGRESS,
      sessionContext: EMPTY_SESSION_CONTEXT,
    };
  const prioritizedTools = new Set<string>();
  const capabilityTools = new Set<string>();
  const turns = recentResourceTurns(page);
  for (const turn of turns) {
    const owner = {
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId: turn.sessionId,
    };
    if (turn.command?.name) {
      addSessionTool(prioritizedTools, `/${turn.command.name}`);
    }
    for (const change of projectAgentEditSummary(page, turn).changes) {
      const resource = projectChangeResource(change);
      if (!resource) continue;
      const key = resourceKey(resource);
      if (changes.size >= MAX_RESOURCE_ENTRIES && !changes.has(key)) continue;
      changes.set(
        key,
        change.resource.kind === "resource"
          ? {
              label: change.resource.resource.relativePath,
              owner,
              resource: change.resource.resource,
              target: change.diffRef ? "diff" : "file",
              diffRef: change.diffRef,
              operation: change.operation,
              additions: change.additions,
              deletions: change.deletions,
            }
          : null,
      );
    }
    const browserOps = (turn.browserOperations ?? []).slice(
      -MAX_RECENT_RESOURCE_ITEMS,
    );
    if (browserOps.length > 0) addSessionTool(capabilityTools, "Browser");
    for (const operation of browserOps) {
      if (
        operation.projectId !== owner.projectId ||
        operation.chatId !== owner.chatId ||
        operation.sessionId !== owner.sessionId ||
        operation.turnId !== turn.id
      )
        continue;
      const label = httpHost(operation.origin);
      if (!label || !operation.tabId) continue;
      if (sources.size >= MAX_RESOURCE_ENTRIES && !sources.has(operation.tabId))
        continue;
      sources.set(operation.tabId, { label, tabId: operation.tabId });
    }
    for (const item of turn.items) {
      if (item.kind === "text") {
        collectPullRequests(item.payload.text, prs);
        continue;
      }
      if (item.kind !== "toolCall") continue;
      const source = item.payload.presentation;
      collectPullRequests(
        ("summary" in source ? source.summary : null) ??
          item.payload.outputSummary,
        prs,
      );
      if (source.kind === "mcp") {
        addSessionTool(
          prioritizedTools,
          source.serverLabel !== "MCP" ? source.serverLabel : source.toolLabel,
        );
      } else if (source.kind === "webSearch") {
        addSessionTool(capabilityTools, "Web search");
      } else if (source.kind === "fetch") {
        addSessionTool(capabilityTools, "Web fetch");
      } else if (source.kind === "execute") {
        addSessionTool(capabilityTools, "Shell");
      } else if (source.kind === "edit" || source.kind === "delete") {
        addSessionTool(capabilityTools, "File edit");
      } else if (source.kind === "read" || source.kind === "search") {
        addSessionTool(capabilityTools, "Code search");
      } else if (source.kind === "subagent") {
        addSessionTool(capabilityTools, "Subagents");
      }
      const label =
        source.kind === "fetch"
          ? source.url && httpHost(source.url)
          : source.kind === "webSearch"
            ? "Search Service"
            : source.kind === "mcp" && source.serverLabel !== "MCP"
              ? source.serverLabel
              : null;
      if (label && sources.size < MAX_RESOURCE_ENTRIES && !sources.has(label))
        sources.set(label, { label, tabId: null });
    }
  }
  const allChanges = [...changes.values()].filter(
    (c): c is TaskChange => c !== null,
  );
  const activeSession =
    page.sessions?.find((entry) => entry.id === page.currentSessionId) ??
    page.sessions?.at(-1) ??
    null;
  const tools: string[] = [];
  for (const tool of prioritizedTools) {
    if (tools.length >= MAX_SESSION_TOOLS) break;
    tools.push(tool);
  }
  for (const tool of capabilityTools) {
    if (tools.length >= MAX_SESSION_TOOLS) break;
    if (!prioritizedTools.has(tool)) tools.push(tool);
  }
  return {
    changes: allChanges,
    outputs: allChanges.filter((c) => c.operation === "created"),
    sources: [...sources.values()],
    prs: [...prs.values()],
    changesCount: changes.size,
    progress: projectTaskProgress(page, chatId),
    sessionContext: {
      bindingId: activeSession?.bindingId ?? null,
      modelId: activeSession?.modelId ?? null,
      tools,
    },
  };
}
