import { type ReactNode } from "react";

import type {
  AcpChatPage,
  AcpItem,
  TurnProjection,
} from "../../../../domain/acp";
import type { AgentArtifactOwner } from "../../../../domain/agentArtifact";
import { RotateCcw } from "../../../../ui/leanIcons";
import { TurnArtifactsSlot } from "./TurnArtifactsSlot";
import { isSideChatId } from "../../../../shared/state/sideChatState";
import { AnswerActions } from "../../transcript/AnswerActions";
import { AnswerActionButton } from "./AcpTurnDates";
import { ChatTranscriptTurnSummary } from "../../transcript/ChatTranscriptFooter";
import { EditSummaryPart } from "../../lazy/editSummaryPart";
import { NavigationPart } from "../../lazy/navigationPart";
import { TranscriptPart } from "../../lazyParts";
import type { AcpChatPresentationProps } from "../acpChatPresentationTypes";
import {
  DeferredBrowserOperations as BrowserOperations,
  DeferredTurnFileActivity as TurnFileActivity,
} from "../activity/DeferredChatDetails";
import { RootHarnessActivities } from "../activity/HarnessActivity";
import { ImageItem } from "../activity/ImageItem";
import { PrimaryActivities } from "../activity/PrimaryActivities";
import { ToolRunningIndicator } from "../activity/WorkedRows";
import { ItemView } from "../activity/TurnActivityItem";
import { RetryTurnButton, TurnFailure } from "./TurnFailure";
import { TurnHeader } from "./TurnHeader";
import { renderTurnPrompts } from "./TurnArtifactsSlot";
import { TurnSessionActivities } from "./TurnSessionActivities";
import { turnHasActivities } from "../../transcript/transcriptSummary";
import {
  chronologicalTurnItems,
  hasSettledTurnEdits,
  promptAttachmentItems,
} from "./acpTurnState";
import { isEditingFiles } from "./turnOwnerHelpers";
import {
  terminalItemLifecycles,
  terminalTurnStates,
  turnReasonErrorItem,
} from "./statusSemantics";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";
import {
  stableFileReferenceOwner,
  stableOpenForTurn,
} from "./turnOwnerHelpers";
import { PlanChip } from "../activity/WorkedRows";

export interface TurnRenderContext {
  page: AcpChatPage;
  dayTimestamps: readonly (number | null | undefined)[];
  rootLabels?: Readonly<Record<string, string>>;
  workspaceChanges?: readonly TurnWorkspaceChange[];
  incompleteTurnIds: ReadonlySet<string>;
  onOpenResource?: AcpChatPresentationProps["onOpenResource"];
  onOpenInEditor?: AcpChatPresentationProps["onOpenInEditor"];
  onRetry?: () => void;
  onReviewChanges?: () => void;
  countIncomplete?: boolean;
  fileSummaryInDock?: boolean;
  inherited?: boolean;
}

export function renderTurnShell(
  turn: TurnProjection,
  inherited: boolean,
  children: ReactNode,
  turnNum = 0,
  before?: ReactNode,
  after?: ReactNode,
) {
  return (
    <section
      className="acp-turn"
      inert={inherited}
      data-turn-state={turn.state}
      aria-label={turnNum && !inherited ? `Turn ${turnNum}` : undefined}
      data-turn-id={turn.id}
      data-session-id={turn.sessionId}
      data-runtime-epoch={turn.runtimeEpoch}
      data-turn-ordinal={turn.ordinal}
    >
      {before}
      <div className="acp-turn__items">{children}</div>
      {after}
    </section>
  );
}

export function buildTurnParts(
  turn: TurnProjection,
  ctx: Pick<
    TurnRenderContext,
    | "page"
    | "rootLabels"
    | "workspaceChanges"
    | "onOpenResource"
    | "onOpenInEditor"
    | "onRetry"
    | "onReviewChanges"
    | "countIncomplete"
    | "fileSummaryInDock"
  >,
  inherited: boolean,
  latest: boolean,
  workspaceIncomplete: boolean,
) {
  const {
    page,
    rootLabels,
    workspaceChanges,
    onOpenResource,
    onOpenInEditor,
    onRetry,
    onReviewChanges,
    countIncomplete,
    fileSummaryInDock,
  } = ctx;
  const primary = turn.items.filter(
    (i) => i.origin === "primary" && i.kind !== "fileChangeDiff",
  );
  const terminal = terminalTurnStates.has(turn.state);
  const stopped = turn.state === "cancelled" || turn.state === "interrupted";
  const promptItems = primary.filter(
    (i) => i.kind === "text" && i.payload.role === "user",
  );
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
    isEditingFiles(page, turn) &&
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
  const interactive = !inherited && turn.sessionId === page.currentSessionId;
  const retryHandler = latest ? onRetry : undefined;
  const fileReferenceOwner: AgentArtifactOwner | undefined =
    rootLabels && page.projectId && page.chatId && page.currentSessionId
      ? stableFileReferenceOwner(
          page.projectId,
          page.chatId,
          page.currentSessionId,
        )
      : undefined;
  const openForTurn =
    interactive && onOpenResource
      ? stableOpenForTurn(
          onOpenResource,
          page.projectId,
          page.chatId,
          turn.sessionId,
        )
      : undefined;
  const viewItem = (
    item: AcpItem,
    extra?: {
      turnState?: typeof turn.state;
      selectableTurnId?: typeof turn.id;
      open?: boolean;
    },
  ) => (
    <ItemView
      key={item.id}
      item={item}
      turnState={extra?.turnState}
      selectableTurnId={extra?.selectableTurnId}
      interactive={interactive}
      fileReferenceOwner={fileReferenceOwner}
      onOpenResource={extra?.open ? openForTurn : undefined}
    />
  );
  const renderItem = (item: AcpItem) => viewItem(item, { open: true });
  const running = turn.state === "running" || turn.state === "waitingModel";
  const actions = finalAnswer?.payload.text ? (
    <AnswerActions
      text={finalAnswer.payload.text}
      createdAt={finalAnswer.createdAt}
      page={page}
      forkable={latest}
    >
      {retryHandler && !failed && (
        <AnswerActionButton label="Retry" onClick={retryHandler}>
          <RotateCcw size={14} aria-hidden="true" />
        </AnswerActionButton>
      )}
    </AnswerActions>
  ) : null;

  const head = (
    <>
      {turn.attachedContext && (
        <TranscriptPart
          part="SentAnnotations"
          contexts={turn.attachedContext}
        />
      )}
      {attachmentItems.length > 0 && (
        <div className="acp-turn__attachments" aria-label="Prompt attachments">
          {attachmentItems.map((i) => (
            <ImageItem key={i.id} item={i} thumbnail />
          ))}
        </div>
      )}
      {renderTurnPrompts(promptItems, turn, interactive)}
    </>
  );
  const summary = (
    items: readonly AcpItem[] = workingItems,
    withMeta = true,
    itemsOnly = false,
  ) => {
    const content = (
      <>
        {items.length > 0 && (
          <PrimaryActivities
            items={items}
            running={running}
            interactive={interactive}
            fileReferenceOwner={fileReferenceOwner}
            onOpenResource={openForTurn}
          />
        )}
        {withMeta && (
          <>
            <TurnSessionActivities activities={turn.sessionActivities} />
            <BrowserOperations
              operations={turn.browserOperations ?? []}
              collapsed={turn.browserOperationsCollapsed ?? 0}
            />
          </>
        )}
      </>
    );
    return itemsOnly ? (
      content
    ) : (
      <ChatTranscriptTurnSummary
        turn={turn}
        runningHeading={!isSideChatId(page.chatId)}
        steered={workingItems
          .filter((i) => i.kind === "userPrompt")
          .map(renderItem)}
        hasActivities={hasActivities}
        aside={plan && <PlanChip item={plan} />}
      >
        {content}
      </ChatTranscriptTurnSummary>
    );
  };
  const answer = (item: Extract<AcpItem, { kind: "text" }>) =>
    viewItem(item, {
      selectableTurnId: inherited ? undefined : turn.id,
      turnState: turn.state,
    });
  const fileProps = {
    page,
    turn,
    rootLabels,
    workspaceChanges,
    workspaceIncomplete,
    onOpenResource: interactive ? onOpenResource : undefined,
    onOpenInEditor: interactive ? onOpenInEditor : undefined,
  };
  const header = <TurnHeader turn={turn} />;
  const footer = (
    <>
      <RootHarnessActivities
        turn={turn}
        renderItem={(i) =>
          i.id !== failureItem?.id &&
          viewItem(i, { turnState: turn.state, open: true })
        }
      />
      {editingFallback && (
        <div className="acp-editing-files acp-tool-rollup__summary-copy">
          <ToolRunningIndicator />
          <span className="acp-live-shimmer">Editing files</span>
        </div>
      )}
      {fileSummaryInDock ? (
        <>
          {terminal && workspaceIncomplete && (
            <NavigationPart part="WorkspaceTrackingNotice" />
          )}
          {hasSettledTurnEdits(turn, workspaceChanges) && (
            <EditSummaryPart
              part="TurnEditSummary"
              {...fileProps}
              countIncomplete={countIncomplete}
              onReview={onReviewChanges}
            />
          )}
        </>
      ) : (
        terminal && <TurnFileActivity {...fileProps} />
      )}
      {stopped && header}
      {stopped && !finalAnswer && retryHandler && (
        <RetryTurnButton onRetry={retryHandler} />
      )}
      {terminal &&
        !stopped &&
        !finalAnswer &&
        !failureItem &&
        turn.items.some((i) => i.toolState === "declined") && (
          <p className="acp-turn__notice" role="status">
            Turn ended after a tool permission was declined.
          </p>
        )}
      <TurnFailure
        turn={turn}
        onRetry={retryHandler}
        page={latest && interactive ? page : undefined}
        latest={latest}
      />
      <TurnArtifactsSlot
        chatId={page.chatId}
        turnId={turn.id}
        latest={latest}
        interactive={interactive}
      />
    </>
  );

  return [
    terminal,
    workingItems,
    finalAnswer,
    actions,
    hasActivities,
    hasFooter,
    head,
    summary,
    answer,
    footer,
    stopped ? null : header,
  ] as const;
}
