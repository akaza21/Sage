import {
  boundedIdentifier,
  decimalU64Counter,
  safeOrdinal,
} from "../../../../domain/guards";
import type {
  AcpChatPage,
  AcpItem,
  TurnProjection,
} from "../../../../domain/acp";
import type {
  AgentArtifactOpenHandler,
  AgentArtifactOwner,
} from "../../../../domain/agentArtifact";
import type { ProjectRootSummary } from "../../../../domain/project";
import type { ResourceRef } from "../../../../domain/resource";
import type { AcpChatPresentationProps } from "../acpChatPresentationTypes";
import { currentSession } from "./acpTurnState";
import { terminalItemLifecycles, terminalTurnStates } from "./statusSemantics";
import type { OpenResourceTarget } from "../activity/ToolItem";

const MAX_CACHED_OWNERS = 32;
const ownerCache = new Map<string, AgentArtifactOwner>();
const openHandlerCache = new WeakMap<
  NonNullable<AcpChatPresentationProps["onOpenResource"]>,
  Map<string, AgentArtifactOpenHandler>
>();

export function stableFileReferenceOwner(
  projectId: AcpChatPage["projectId"],
  chatId: AcpChatPage["chatId"],
  sessionId: NonNullable<AcpChatPage["currentSessionId"]>,
): AgentArtifactOwner {
  const key = `${projectId}\0${chatId}\0${sessionId}`;
  const cached = ownerCache.get(key);
  if (cached) return cached;
  if (ownerCache.size >= MAX_CACHED_OWNERS) {
    const oldest = ownerCache.keys().next().value;
    if (oldest !== undefined) ownerCache.delete(oldest);
  }
  const owner: AgentArtifactOwner = { projectId, chatId, sessionId };
  ownerCache.set(key, owner);
  return owner;
}

export function stableOpenForTurn(
  onOpenResource: NonNullable<AcpChatPresentationProps["onOpenResource"]>,
  projectId: AcpChatPage["projectId"],
  chatId: AcpChatPage["chatId"],
  sessionId: TurnProjection["sessionId"],
): AgentArtifactOpenHandler {
  let byKey = openHandlerCache.get(onOpenResource);
  if (!byKey) {
    byKey = new Map();
    openHandlerCache.set(onOpenResource, byKey);
  }
  const key = `${projectId}\0${chatId}\0${sessionId}`;
  const cached = byKey.get(key);
  if (cached) return cached;
  if (byKey.size >= MAX_CACHED_OWNERS) {
    const oldest = byKey.keys().next().value;
    if (oldest !== undefined) byKey.delete(oldest);
  }
  const origin = { projectId, chatId, sessionId };
  const handler: AgentArtifactOpenHandler = (
    resource: ResourceRef,
    target: OpenResourceTarget = "file",
  ) => onOpenResource(resource, target, origin);
  byKey.set(key, handler);
  return handler;
}

type SummaryRoot = Pick<ProjectRootSummary, "id" | "name" | "ordinal">;

export function projectRootLabels(
  roots: readonly SummaryRoot[],
): Readonly<Record<string, string>> {
  const counts = new Map<string, number>();
  for (const root of roots)
    counts.set(root.name, (counts.get(root.name) ?? 0) + 1);
  return Object.fromEntries(
    roots.map((root) => [
      root.id,
      (counts.get(root.name) ?? 0) > 1
        ? `${root.name} (root ${root.ordinal + 1})`
        : root.name,
    ]),
  );
}

export function projectRootLabelKey(roots: readonly SummaryRoot[]): string {
  return roots
    .map((root) => `${root.id}\0${root.name}\0${root.ordinal}`)
    .join("\n");
}

const boundedId = (value: unknown): value is string =>
  boundedIdentifier(value) !== null;

const canonicalCounter = (value: unknown): value is string =>
  decimalU64Counter(value, { allowZero: true }) !== null;

export function validTurnOwner(
  page: AcpChatPage,
  turn: TurnProjection,
): boolean {
  return (
    [page.projectId, page.chatId, turn.id, turn.sessionId].every(boundedId) &&
    canonicalCounter(turn.runtimeEpoch) &&
    safeOrdinal(turn.ordinal) !== null
  );
}

export function itemOwnershipMatches(
  page: AcpChatPage,
  turn: TurnProjection,
  item: AcpItem,
): boolean {
  if (
    !validTurnOwner(page, turn) ||
    ![item.id, item.projectId, item.chatId, item.sessionId, item.turnId].every(
      boundedId,
    ) ||
    !canonicalCounter(item.runtimeEpoch) ||
    safeOrdinal(item.ordinal) === null ||
    !Number.isSafeInteger(item.updatedAt)
  ) {
    return false;
  }
  const originMatches =
    (item.origin === "primary" && item.activityId === null) ||
    (item.origin === "harnessActivity" &&
      item.activityId !== null &&
      boundedId(item.activityId) &&
      turn.activities.some(
        (activity) =>
          boundedId(activity.id) &&
          boundedId(activity.turnId) &&
          activity.id === item.activityId &&
          activity.turnId === turn.id,
      ));
  return (
    page.sessions.some((session) => session.id === turn.sessionId) &&
    item.projectId === page.projectId &&
    item.chatId === page.chatId &&
    item.sessionId === turn.sessionId &&
    item.turnId === turn.id &&
    item.runtimeEpoch === turn.runtimeEpoch &&
    originMatches
  );
}

export function isEditingFiles(page: AcpChatPage, turn: TurnProjection) {
  return (
    turn.sessionId === page.currentSessionId &&
    currentSession(page)?.runtimeEpoch === turn.runtimeEpoch &&
    !terminalTurnStates.has(turn.state) &&
    turn.items.some(
      (item) =>
        item.kind === "fileChangeDiff" &&
        !terminalItemLifecycles.has(item.lifecycle) &&
        itemOwnershipMatches(page, turn, item),
    )
  );
}
