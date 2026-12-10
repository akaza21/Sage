import { type ReactNode } from "react";

import type {
  AcpChatPage,
  AcpItem,
  TurnProjection,
} from "../../../../domain/acp";
import type { AgentArtifactOwner } from "../../../../domain/agentArtifact";
import { RotateCcw } from "../../../../ui/leanIcons";
import { AnswerActions } from "../../transcript/AnswerActions";
import { TranscriptPart } from "../../lazyParts";
import type { AcpChatPresentationProps } from "../acpChatPresentationTypes";
import { ImageItem } from "../activity/ImageItem";
import { ItemView } from "../activity/TurnActivityItem";
import { AnswerActionButton } from "./AcpTurnDates";
import { analyzeTurnItems } from "./acpTurnState";
import { renderTurnPrompts } from "./TurnArtifactsSlot";
import { TurnFooter } from "./TurnFooter";
import { TurnHeader } from "./TurnHeader";
import {
  isEditingFiles,
  stableFileReferenceOwner,
  stableOpenForTurn,
} from "./turnOwnerHelpers";
import { TurnSummaryView } from "./TurnSummaryView";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";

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
  const {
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
  } = analyzeTurnItems(turn, isEditingFiles(page, turn), latest);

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
  ) => (
    <TurnSummaryView
      chatId={page.chatId}
      turn={turn}
      items={items}
      workingItems={workingItems}
      plan={plan}
      running={running}
      interactive={interactive}
      hasActivities={hasActivities}
      withMeta={withMeta}
      itemsOnly={itemsOnly}
      fileReferenceOwner={fileReferenceOwner}
      openForTurn={openForTurn}
      renderSteeredItem={renderItem}
    />
  );
  const answer = (item: Extract<AcpItem, { kind: "text" }>) =>
    viewItem(item, {
      selectableTurnId: inherited ? undefined : turn.id,
      turnState: turn.state,
    });
  const header = <TurnHeader turn={turn} />;
  const footer = (
    <TurnFooter
      page={page}
      turn={turn}
      rootLabels={rootLabels}
      workspaceChanges={workspaceChanges}
      workspaceIncomplete={workspaceIncomplete}
      countIncomplete={countIncomplete}
      fileSummaryInDock={fileSummaryInDock}
      terminal={terminal}
      stopped={stopped}
      hasFinalAnswer={Boolean(finalAnswer)}
      failureItemId={failureItem?.id}
      editingFallback={editingFallback}
      latest={latest}
      interactive={interactive}
      header={header}
      onOpenResource={onOpenResource}
      onOpenInEditor={onOpenInEditor}
      onReviewChanges={onReviewChanges}
      retryHandler={retryHandler}
      renderHarnessItem={(item) =>
        viewItem(item, { turnState: turn.state, open: true })
      }
    />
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

export function estimateTurnBlockCount(turn: TurnProjection): number {
  let count =
    1 +
    Math.max(0, turn.items.length - 6) +
    Math.max(0, turn.activities.length - 4);
  for (const item of turn.items) {
    if (
      item.kind === "text" &&
      item.payload.role === "assistant" &&
      item.payload.text.length > 2_400
    )
      count += Math.ceil(item.payload.text.length / 1_800);
  }
  return count;
}
