import { Fragment, memo, useMemo, useRef } from "react";

import type { AcpChatPage, TurnProjection } from "../../../domain/acp";
import { isTauriRuntime } from "../../../ports/desktopRuntime";
import { acpDesktop } from "../../../services/acpDesktop";
import type { TurnListHost } from "../chatScroll";
import { EditSummaryPart, NavigationPart } from "../lazyParts";
import { TurnDaySeparator } from "./AcpTurnDates";
import { turnPropsUnchanged } from "./acpTurnState";
import { projectRootLabelKey, projectRootLabels } from "./agentEditSummary";
import { VirtualTurnList } from "./VirtualTurnList";
import {
  estimateTurnBlockCount,
  projectTurnBlocks,
} from "./turnPresentationBlocks";
import { buildTurnParts, renderTurnShell } from "./turnViewModel";
import { PromptPageContext } from "./TurnPrompts";
import { useTurnWorkspaceChanges } from "./turnWorkspaceBridge";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";
import { useTurnDayTimestamps } from "./useTurnDayTimestamps";

import type { AcpChatPresentationProps } from "./acpChatPresentationTypes";
export type { AcpChatPresentationProps } from "./acpChatPresentationTypes";

export const Turn = memo(function Turn({
  page,
  turn,
  rootLabels,
  workspaceChanges,
  workspaceIncomplete = false,
  onOpenResource,
  onRetry,
  inherited = false,
  latest = false,
  fileSummaryInDock = false,
}: {
  page: AcpChatPage;
  turn: TurnProjection;
  inherited?: boolean;
  latest?: boolean;
  fileSummaryInDock?: boolean;
  rootLabels?: Readonly<Record<string, string>>;
  workspaceChanges?: readonly TurnWorkspaceChange[];
  workspaceIncomplete?: boolean;
  onOpenResource?: AcpChatPresentationProps["onOpenResource"];
  onRetry?: () => void;
}) {
  const [
    ,
    ,
    finalAnswer,
    actions,
    ,
    ,
    head,
    summary,
    answer,
    footer,
    compactHeader,
  ] = buildTurnParts(
    turn,
    {
      page,
      rootLabels,
      workspaceChanges,
      onOpenResource,
      onRetry,
      fileSummaryInDock,
    },
    inherited,
    latest,
    workspaceIncomplete,
  );
  return (
    <>
      {renderTurnShell(
        turn,
        inherited,
        <>
          {head}
          {summary()}
          {finalAnswer ? answer(finalAnswer) : null}
          {footer}
        </>,
        page.turns.indexOf(turn) + 1 || turn.ordinal + 1,
        compactHeader,
        !inherited && actions,
      )}
      {inherited && actions}
    </>
  );
}, turnPropsUnchanged);

export function AcpChatPresentation({
  page,
  onOpenResource,
  hasEarlier,
  loadingEarlier,
  historyError,
  onLoadEarlier,
  projectRoots,
  retentionIncomplete,
  onRetry,
  onReviewChanges,
  editSummaryContainer,
}: AcpChatPresentationProps) {
  const { changes: workspaceChanges, incompleteTurnIds } =
    useTurnWorkspaceChanges(page, isTauriRuntime());
  const navigationRef = useRef<TurnListHost | null>(null);
  const countIncomplete = page.nextCursor !== null || retentionIncomplete;
  const dayTimestamps = useTurnDayTimestamps(page.turns);
  const labelsKey = projectRootLabelKey(projectRoots);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const labels = useMemo(() => projectRootLabels(projectRoots), [labelsKey]);
  const turnContext = {
    page,
    rootLabels: projectRoots.length > 0 ? labels : undefined,
    workspaceChanges,
    onOpenResource,
    onRetry,
    fileSummaryInDock: editSummaryContainer !== undefined,
  };
  const renderTurn = (turn: TurnProjection, index: number) => (
    <Fragment key={turn.id}>
      <TurnDaySeparator timestamp={dayTimestamps[index]} />
      <Turn
        {...turnContext}
        turn={turn}
        workspaceIncomplete={incompleteTurnIds.has(turn.id)}
        latest={index === page.turns.length - 1}
      />
    </Fragment>
  );
  const virtualize =
    page.turns.length > 40 ||
    page.turns.reduce((sum, turn) => sum + estimateTurnBlockCount(turn), 0) >
      48;
  return (
    <>
      <NavigationPart
        part="ChatNavigation"
        key={`navigation:${page.projectId}:${page.chatId}`}
        turns={page.turns}
        chatId={page.chatId}
        hostRef={navigationRef}
        incomplete={hasEarlier || countIncomplete}
      />
      {hasEarlier || historyError || countIncomplete ? (
        <NavigationPart
          part="AcpHistoryNotices"
          scope={JSON.stringify([page.chatId, page.currentSessionId])}
          hasEarlier={hasEarlier}
          loadingEarlier={loadingEarlier}
          historyError={historyError}
          onLoadEarlier={onLoadEarlier}
          unloaded={page.nextCursor !== null}
          retentionIncomplete={retentionIncomplete}
        />
      ) : null}
      <PromptPageContext value={page}>
        {virtualize ? (
          <VirtualTurnList
            key={`turns:${page.projectId}:${page.chatId}`}
            turns={page.turns}
            blocks={projectTurnBlocks(
              page.turns,
              {
                ...turnContext,
                dayTimestamps,
                incompleteTurnIds,
              },
              renderTurn,
            )}
            navigationRef={navigationRef}
          />
        ) : (
          page.turns.map(renderTurn)
        )}
      </PromptPageContext>
      {editSummaryContainer !== undefined ? (
        <EditSummaryPart
          part="TurnEditSummary"
          onOpenResource={onOpenResource}
          key={page.projectId + ":" + page.chatId + ":" + page.currentSessionId}
          dock={editSummaryContainer}
          page={page}
          rootLabels={labels}
          countIncomplete={countIncomplete}
          workspaceChanges={workspaceChanges}
          workspaceIncomplete={incompleteTurnIds.size > 0}
          onRecordDisposition={acpDesktop.recordAgentEditDisposition}
          onReview={onReviewChanges}
        />
      ) : null}
    </>
  );
}

export default AcpChatPresentation;
