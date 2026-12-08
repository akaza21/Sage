import {
  Fragment,
  Suspense,
  lazy,
  memo,
  useCallback,
  useMemo,
  useRef,
} from "react";

import type { AcpChatPage, TurnProjection } from "../../../domain/acp";
import { isTauriRuntime } from "../../../ports/desktopRuntime";
import type { TurnListHost } from "../transcript/chatScroll";
import { EditSummaryPart } from "../lazy/editSummaryPart";
import { NavigationPart } from "../lazy/navigationPart";
import { TurnDaySeparator } from "./turns/AcpTurnDates";
import { turnPropsUnchanged } from "./turns/acpTurnState";
import {
  projectRootLabelKey,
  projectRootLabels,
} from "./turns/turnOwnerHelpers";
const LazyVirtualTurnList = lazy(() =>
  import("./turns/VirtualTurnList").then((m) => ({
    default: m.VirtualTurnList,
  })),
);
import {
  createTurnBlocksCache,
  estimateTurnBlockCount,
  projectTurnBlocks,
  type TurnBlocksCache,
} from "./turns/turnPresentationBlocks";
import { buildTurnParts, renderTurnShell } from "./turns/turnViewModel";
import { PromptPageContext } from "./acpChatPresentationTypes";
import { useTurnWorkspaceChanges } from "./turns/turnWorkspaceBridge";
import type { TurnWorkspaceChange } from "./turns/turnWorkspaceChanges";
import { useTurnDayTimestamps } from "./turns/useTurnDayTimestamps";

import type { AcpChatPresentationProps } from "./acpChatPresentationTypes";
export type { AcpChatPresentationProps } from "./acpChatPresentationTypes";

export const Turn = memo(function Turn(props: {
  page: AcpChatPage;
  turn: TurnProjection;
  inherited?: boolean;
  latest?: boolean;
  fileSummaryInDock?: boolean;
  countIncomplete?: boolean;
  rootLabels?: Readonly<Record<string, string>>;
  workspaceChanges?: readonly TurnWorkspaceChange[];
  workspaceIncomplete?: boolean;
  onOpenResource?: AcpChatPresentationProps["onOpenResource"];
  onOpenInEditor?: AcpChatPresentationProps["onOpenInEditor"];
  onRetry?: () => void;
  onReviewChanges?: () => void;
}) {
  const {
    page,
    turn,
    workspaceIncomplete = false,
    inherited = false,
    latest = false,
  } = props;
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
  ] = buildTurnParts(turn, props, inherited, latest, workspaceIncomplete);
  return (
    <>
      {renderTurnShell(
        turn,
        inherited,
        <>
          {head}
          {summary()}
          {finalAnswer && answer(finalAnswer)}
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

export const AcpChatPresentation = memo(function AcpChatPresentation({
  page,
  onOpenResource,
  onOpenInEditor,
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
  const unloaded = page.nextCursor !== null;
  const countIncomplete = unloaded || retentionIncomplete;
  const dayTimestamps = useTurnDayTimestamps(page.turns);
  const labelsKey = projectRootLabelKey(projectRoots);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- labelsKey serializes projectRoots identity and labels
  const labels = useMemo(() => projectRootLabels(projectRoots), [labelsKey]);
  const fileSummaryInDock = editSummaryContainer !== undefined;
  const rootLabels = projectRoots.length > 0 ? labels : undefined;
  const turnContext = useMemo(
    () => ({
      page,
      rootLabels,
      workspaceChanges,
      onOpenResource,
      onOpenInEditor,
      onRetry,
      onReviewChanges,
      countIncomplete,
      fileSummaryInDock,
    }),
    [
      countIncomplete,
      fileSummaryInDock,
      onOpenInEditor,
      onOpenResource,
      onRetry,
      onReviewChanges,
      page,
      rootLabels,
      workspaceChanges,
    ],
  );
  const latestRenderRef = useRef({
    turnContext,
    dayTimestamps,
    incompleteTurnIds,
    onRetry,
    turnCount: page.turns.length,
  });
  latestRenderRef.current = {
    turnContext,
    dayTimestamps,
    incompleteTurnIds,
    onRetry,
    turnCount: page.turns.length,
  };
  const renderTurn = useCallback((turn: TurnProjection, index: number) => {
    const current = latestRenderRef.current;
    const latest = index === current.turnCount - 1;
    return (
      <Fragment key={turn.id}>
        <TurnDaySeparator timestamp={current.dayTimestamps[index]} />
        <Turn
          {...current.turnContext}
          onRetry={latest ? current.onRetry : undefined}
          turn={turn}
          workspaceIncomplete={current.incompleteTurnIds.has(turn.id)}
          latest={latest}
        />
      </Fragment>
    );
  }, []);
  const virtualize = useMemo(
    () =>
      page.turns.length > 40 ||
      page.turns.reduce((sum, turn) => sum + estimateTurnBlockCount(turn), 0) >
        48,
    [page.turns],
  );
  const blocksCacheRef = useRef<TurnBlocksCache | null>(null);
  const virtualBlocks = useMemo(() => {
    if (!virtualize) return [];
    blocksCacheRef.current ??= createTurnBlocksCache();
    return projectTurnBlocks(
      page.turns,
      { ...turnContext, dayTimestamps, incompleteTurnIds },
      renderTurn,
      blocksCacheRef.current,
    );
  }, [
    dayTimestamps,
    incompleteTurnIds,
    page.turns,
    renderTurn,
    turnContext,
    virtualize,
  ]);
  const chatKey = `${page.projectId}:${page.chatId}`;
  return (
    <>
      <NavigationPart
        part="ChatNavigation"
        key={`navigation:${chatKey}`}
        turns={page.turns}
        chatId={page.chatId}
        hostRef={navigationRef}
        incomplete={hasEarlier || countIncomplete}
      />
      {(hasEarlier || historyError || countIncomplete) && (
        <NavigationPart
          part="AcpHistoryNotices"
          scope={JSON.stringify([page.chatId, page.currentSessionId])}
          hasEarlier={hasEarlier}
          loadingEarlier={loadingEarlier}
          historyError={historyError}
          onLoadEarlier={onLoadEarlier}
          unloaded={unloaded}
          retentionIncomplete={retentionIncomplete}
        />
      )}
      <PromptPageContext value={page}>
        {virtualize ? (
          <Suspense fallback={page.turns.map(renderTurn)}>
            <LazyVirtualTurnList
              key={`turns:${chatKey}`}
              turns={page.turns}
              blocks={virtualBlocks}
              navigationRef={navigationRef}
            />
          </Suspense>
        ) : (
          page.turns.map(renderTurn)
        )}
      </PromptPageContext>
      {editSummaryContainer && (
        <EditSummaryPart
          part="DockTerminals"
          dock={editSummaryContainer}
          page={page}
          rootLabels={rootLabels}
        />
      )}
    </>
  );
});

export default AcpChatPresentation;
