import type { AcpChatPage } from "../domain/acpProjection";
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

const MAX_PR_LINKS = 16;
const GITHUB_PR_RE = /https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)/g;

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

/** The chat's recent changes, created outputs, sources and PR links, for Overview. */
export function projectTaskResources(
  page: AcpChatPage | null,
  chatId: string | null,
) {
  const changes = new Map<string, TaskChange | null>();
  const sources = new Map<string, TaskSource>();
  const prs = new Map<string, TaskPullRequest>();
  if (!page || page.chatId !== chatId)
    return { changes: [], outputs: [], sources: [], prs: [], changesCount: 0 };
  for (const turn of recentResourceTurns(page)) {
    const owner = {
      projectId: page.projectId,
      chatId: page.chatId,
      sessionId: turn.sessionId,
    };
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
    for (const operation of (turn.browserOperations ?? []).slice(
      -MAX_RECENT_RESOURCE_ITEMS,
    )) {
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
  return {
    changes: allChanges,
    outputs: allChanges.filter((c) => c.operation === "created"),
    sources: [...sources.values()],
    prs: [...prs.values()],
    changesCount: changes.size,
  };
}
