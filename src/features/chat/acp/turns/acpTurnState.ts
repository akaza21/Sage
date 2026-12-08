import type {
  AcpChatPage,
  AcpItem,
  AcpSessionAction,
  AgentSessionProjection,
  SageTurnId,
  TurnProjection,
} from "../../../../domain/acp";
import {
  terminalItemLifecycles,
  terminalTurnStates,
  turnReasonErrorItem,
} from "./statusSemantics";
import { turnHasActivities } from "../../transcript/transcriptSummary";
import { currentNonterminalTurn } from "./currentNonterminalTurn";

const isUserText = (item: AcpItem) =>
  item.kind === "text" && item.payload.role === "user";

export function turnBindingId(page: AcpChatPage, turn: TurnProjection) {
  return page.sessions.find((session) => session.id === turn.sessionId)
    ?.bindingId;
}

function promptAttachmentItems(
  items: readonly AcpItem[],
): Extract<AcpItem, { kind: "image" }>[] {
  const prompt = [...items].reverse().find(isUserText);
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
  page: Pick<AcpChatPage, "sessions" | "currentSessionId">,
): AgentSessionProjection | null {
  if (!page.currentSessionId) return null;
  return (
    page.sessions.find((session) => session.id === page.currentSessionId) ??
    null
  );
}

const sessionActionCapability = {
  compact: "nativeSessionCompact",
  review: "nativeReview",
} as const;

export function sessionActionAvailable(
  page: AcpChatPage | null | undefined,
  kind: AcpSessionAction["kind"],
): boolean {
  const session = page ? currentSession(page) : null;
  return Boolean(
    session?.runtimeEpoch &&
    session.capabilities[sessionActionCapability[kind]] &&
    !currentNonterminalTurn(page ?? null),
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
      (candidate) => candidate.origin === "primary" && isUserText(candidate),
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

function chronologicalTurnItems(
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
        !isUserText(item) &&
        !(terminal && item.kind === "text" && !item.payload.text.trim()),
    )
    .sort(
      (left, right) =>
        (Number.isFinite(left.ordinal) ? left.ordinal : Infinity) -
        (Number.isFinite(right.ordinal) ? right.ordinal : Infinity),
    );
}

export function hasSettledTurnEdits(
  turn: TurnProjection,
  workspaceChanges?: readonly { turnId: string }[],
): boolean {
  return (
    turn.items.some(
      (i) =>
        i.kind === "fileChangeDiff" && terminalItemLifecycles.has(i.lifecycle),
    ) || !!workspaceChanges?.some((c) => c.turnId === turn.id)
  );
}

export function analyzeTurnItems(
  turn: TurnProjection,
  editingFiles: boolean,
  latest: boolean,
) {
  const primary = turn.items.filter(
    (i) => i.origin === "primary" && i.kind !== "fileChangeDiff",
  );
  const terminal = terminalTurnStates.has(turn.state);
  const stopped = turn.state === "cancelled" || turn.state === "interrupted";
  const promptItems = primary.filter(isUserText);
  const attachmentItems = promptAttachmentItems(primary);
  const chrono = chronologicalTurnItems(
    primary,
    new Set(attachmentItems.map((i) => i.id)),
    terminal,
    turn.sessionActivities?.some((a) => a.kind === "compaction"),
  );
  let tailItem: AcpItem | undefined;
  let plan: Extract<AcpItem, { kind: "plan" }> | undefined;
  let liveThought: AcpItem | undefined;
  for (let i = chrono.length - 1; i >= 0; i -= 1) {
    const item = chrono[i]!;
    if (
      terminal &&
      !plan &&
      item.kind === "plan" &&
      item.payload.entries.length > 0
    ) {
      plan = item;
    }
    if (
      terminal &&
      !tailItem &&
      item.kind !== "plan" &&
      item.kind !== "thoughtSummary" &&
      item.kind !== "error"
    ) {
      tailItem = item;
    }
    if (
      !liveThought &&
      item.kind === "thoughtSummary" &&
      !terminalItemLifecycles.has(item.lifecycle)
    ) {
      liveThought = item;
    }
    if ((!terminal || (tailItem && plan)) && liveThought) break;
  }
  const finalAnswer =
    tailItem?.kind === "text" && tailItem.payload.role === "assistant"
      ? tailItem
      : undefined;
  const failed = turn.state === "failed";
  const failureItem = failed ? turnReasonErrorItem(turn) : undefined;
  const workingItems = chrono.filter(
    (i) =>
      i.id !== failureItem?.id &&
      i.id !== finalAnswer?.id &&
      !(terminal && i.kind === "plan") &&
      (i.kind !== "thoughtSummary" ||
        terminalItemLifecycles.has(i.lifecycle) ||
        (!terminal && i.id === liveThought?.id)),
  );
  const editingFallback =
    editingFiles &&
    !turn.items.some(
      (i) =>
        i.kind === "toolCall" &&
        i.toolState === "inProgress" &&
        i.payload.presentation.kind === "edit",
    );
  const hasActivities = turnHasActivities(
    turn,
    workingItems.length + (plan ? 1 : 0),
  );
  const hasFooter = !!(
    terminal ||
    finalAnswer?.payload.text ||
    editingFallback ||
    latest ||
    turn.items.some(
      (i) => i.origin === "harnessActivity" && i.activityId === null,
    )
  );
  const running = turn.state === "running" || turn.state === "waitingModel";
  return {
    terminal,
    stopped,
    promptItems,
    attachmentItems,
    plan,
    finalAnswer,
    failed,
    failureItem,
    workingItems,
    editingFallback,
    hasActivities,
    hasFooter,
    running,
  };
}

export function turnPropsUnchanged(
  left: {
    turn: TurnProjection;
    page: AcpChatPage;
    rootLabels?: unknown;
    workspaceChanges?: unknown;
    workspaceIncomplete?: boolean;
    countIncomplete?: boolean;
    latest?: boolean;
    fileSummaryInDock?: boolean;
    onOpenResource?: unknown;
    onOpenInEditor?: unknown;
    onRetry?: unknown;
    onReviewChanges?: unknown;
  },
  right: {
    turn: TurnProjection;
    page: AcpChatPage;
    rootLabels?: unknown;
    workspaceChanges?: unknown;
    workspaceIncomplete?: boolean;
    countIncomplete?: boolean;
    latest?: boolean;
    fileSummaryInDock?: boolean;
    onOpenResource?: unknown;
    onOpenInEditor?: unknown;
    onRetry?: unknown;
    onReviewChanges?: unknown;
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
    left.countIncomplete === right.countIncomplete &&
    left.latest === right.latest &&
    (!(left.latest || right.latest) ||
      lp.sessionSurface === rp.sessionSurface) &&
    turnBindingId(lp, left.turn) === turnBindingId(rp, right.turn) &&
    left.fileSummaryInDock === right.fileSummaryInDock &&
    left.onOpenResource === right.onOpenResource &&
    left.onOpenInEditor === right.onOpenInEditor &&
    (!(left.latest || right.latest) || left.onRetry === right.onRetry) &&
    left.onReviewChanges === right.onReviewChanges
  );
}
