import type {
  AcpChatPage,
  AcpItem,
  AcpSessionAction,
  AgentSessionProjection,
  SageTurnId,
  TurnProjection,
} from "../../../domain/acp";
import { terminalItemLifecycles } from "./statusSemantics";

export function turnBindingId(page: AcpChatPage, turn: TurnProjection) {
  return page.sessions.find((session) => session.id === turn.sessionId)
    ?.bindingId;
}

export function promptAttachmentItems(
  items: readonly AcpItem[],
): Extract<AcpItem, { kind: "image" }>[] {
  let prompt: AcpItem | undefined;
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item?.kind === "text" && item.payload.role === "user") {
      prompt = item;
      break;
    }
  }
  const answer = items.find(
    (item) => item.kind === "text" && item.payload.role === "assistant",
  );
  return items.filter(
    (item): item is Extract<AcpItem, { kind: "image" }> =>
      item.kind === "image" &&
      item.payload.source === "user" &&
      (!prompt || item.ordinal > prompt.ordinal) &&
      item.ordinal < (answer?.ordinal ?? Infinity),
  );
}

/** States in which a turn is live: it can be cancelled and a new prompt can queue behind it. */
export const liveTurnStates: ReadonlySet<TurnProjection["state"]> = new Set<
  TurnProjection["state"]
>([
  "sending",
  "running",
  "waitingModel",
  "waitingTool",
  "waitingApproval",
  "waitingUser",
]);

export function currentSession(
  page: AcpChatPage,
): AgentSessionProjection | null {
  if (!page.currentSessionId) return null;
  return (
    page.sessions.find((session) => session.id === page.currentSessionId) ??
    null
  );
}

export function latestRetryPrompt(page: AcpChatPage): {
  turnId: SageTurnId;
  prompt: string;
  action?: AcpSessionAction;
  bindingId: AgentSessionProjection["bindingId"];
  modelId: AgentSessionProjection["modelId"];
} | null {
  const session = currentSession(page);
  const turn = page.turns.at(-1);
  const item = [...(turn?.items ?? [])]
    .reverse()
    .find(
      (candidate) =>
        candidate.origin === "primary" &&
        candidate.kind === "text" &&
        candidate.payload.role === "user",
    );
  return session &&
    turn?.sessionId === session.id &&
    !turn.unrecognizedAction &&
    item?.kind === "text"
    ? {
        turnId: turn.id,
        prompt: item.payload.text,
        ...(turn.sessionAction ? { action: turn.sessionAction } : {}),
        bindingId: session.bindingId,
        modelId: session.modelId,
      }
    : null;
}

export function cancellableTurnId(page: AcpChatPage): SageTurnId | null {
  const session = currentSession(page);
  if (!session?.runtimeEpoch || !session.capabilities.cancel) return null;
  const active = page.turns.filter(
    (turn) =>
      turn.sessionId === session.id &&
      turn.runtimeEpoch === session.runtimeEpoch &&
      liveTurnStates.has(turn.state),
  );
  return active.length === 1 ? active[0].id : null;
}

export function rootActivities(turn: TurnProjection) {
  const activityIds = new Set(turn.activities.map((activity) => activity.id));
  const itemActivities = new Map(
    turn.items.map((item) => [item.id, item.activityId] as const),
  );
  return turn.activities.filter(
    (activity) =>
      !activity.parentActivityId ||
      !activityIds.has(activity.parentActivityId) ||
      itemActivities.get(activity.parentItemId) !== activity.parentActivityId,
  );
}

export function chronologicalTurnItems(
  primary: readonly AcpItem[],
  attachmentIds: ReadonlySet<string>,
  terminal: boolean,
  hideCompactionNotice = false,
) {
  return primary
    .filter(
      (item) =>
        !attachmentIds.has(item.id) &&
        !(hideCompactionNotice && item.kind === "compactionNotice") &&
        // Settled reasoning stays only when it has a summary to open to.
        !(
          item.kind === "thoughtSummary" &&
          terminalItemLifecycles.has(item.lifecycle) &&
          !item.payload.summary.trim()
        ) &&
        !(item.kind === "text" && item.payload.role === "user") &&
        !(terminal && item.kind === "text" && !item.payload.text.trim()),
    )
    .sort(
      (left, right) =>
        (Number.isFinite(left.ordinal) ? left.ordinal : Infinity) -
        (Number.isFinite(right.ordinal) ? right.ordinal : Infinity),
    );
}

export function turnPropsUnchanged(
  left: {
    turn: TurnProjection;
    page: AcpChatPage;
    rootLabels?: unknown;
    workspaceChanges?: unknown;
    workspaceIncomplete?: boolean;
    latest?: boolean;
    fileSummaryInDock?: boolean;
    onOpenResource?: unknown;
    onRetry?: unknown;
  },
  right: {
    turn: TurnProjection;
    page: AcpChatPage;
    rootLabels?: unknown;
    workspaceChanges?: unknown;
    workspaceIncomplete?: boolean;
    latest?: boolean;
    fileSummaryInDock?: boolean;
    onOpenResource?: unknown;
    onRetry?: unknown;
  },
): boolean {
  const lp = left.page;
  const rp = right.page;
  return (
    left.turn === right.turn &&
    lp.turns.indexOf(left.turn) === rp.turns.indexOf(right.turn) &&
    currentSession(lp)?.runtimeEpoch === currentSession(rp)?.runtimeEpoch &&
    lp.projectId === rp.projectId &&
    lp.chatId === rp.chatId &&
    lp.currentSessionId === rp.currentSessionId &&
    left.rootLabels === right.rootLabels &&
    left.workspaceChanges === right.workspaceChanges &&
    left.workspaceIncomplete === right.workspaceIncomplete &&
    left.latest === right.latest &&
    (!(left.latest || right.latest) ||
      lp.sessionSurface === rp.sessionSurface) &&
    turnBindingId(lp, left.turn) === turnBindingId(rp, right.turn) &&
    left.fileSummaryInDock === right.fileSummaryInDock &&
    left.onOpenResource === right.onOpenResource &&
    left.onRetry === right.onRetry
  );
}
