import type { ReactNode } from "react";
import type {
  AcpChatPage,
  AcpItem,
  TurnProjection,
} from "../../../../domain/acp";
import { EditSummaryPart } from "../../lazy/editSummaryPart";
import { NavigationPart } from "../../lazy/navigationPart";
import type { AcpChatPresentationProps } from "../acpChatPresentationTypes";
import { LazyModuleBoundary } from "../../../../ui/LazyModuleBoundary";
import { DeferredTurnFileActivity as TurnFileActivity } from "../activity/DeferredChatDetails";
import { ToolRunningIndicator } from "../activity/WorkedRows";
import { hasSettledTurnEdits, rootActivities } from "./acpTurnState";

const loadHarnessActivities = () =>
  import("../activity/HarnessActivity").then(({ RootHarnessActivities }) => ({
    default: RootHarnessActivities,
  }));
import { TurnArtifactsSlot } from "./TurnArtifactsSlot";
import { RetryTurnButton, TurnFailure } from "./TurnFailure";
import type { TurnWorkspaceChange } from "./turnWorkspaceChanges";

export interface TurnFooterProps {
  page: AcpChatPage;
  turn: TurnProjection;
  rootLabels?: Readonly<Record<string, string>>;
  workspaceChanges?: readonly TurnWorkspaceChange[];
  workspaceIncomplete: boolean;
  countIncomplete?: boolean;
  fileSummaryInDock?: boolean;
  terminal: boolean;
  stopped: boolean;
  hasFinalAnswer: boolean;
  failureItemId?: string;
  editingFallback: boolean;
  latest: boolean;
  interactive: boolean;
  header: ReactNode;
  onOpenResource?: AcpChatPresentationProps["onOpenResource"];
  onOpenInEditor?: AcpChatPresentationProps["onOpenInEditor"];
  onReviewChanges?: () => void;
  retryHandler?: () => void;
  renderHarnessItem: (item: AcpItem) => ReactNode;
}

export function TurnFooter({
  page,
  turn,
  rootLabels,
  workspaceChanges,
  workspaceIncomplete,
  countIncomplete,
  fileSummaryInDock,
  terminal,
  stopped,
  hasFinalAnswer,
  failureItemId,
  editingFallback,
  latest,
  interactive,
  header,
  onOpenResource,
  onOpenInEditor,
  onReviewChanges,
  retryHandler,
  renderHarnessItem,
}: TurnFooterProps) {
  const fileProps = {
    page,
    turn,
    rootLabels,
    workspaceChanges,
    workspaceIncomplete,
    onOpenResource: interactive ? onOpenResource : undefined,
    onOpenInEditor: interactive ? onOpenInEditor : undefined,
  };

  return (
    <>
      {rootActivities(turn).length > 0 && (
        <LazyModuleBoundary
          label="Harness activity"
          load={loadHarnessActivities}
          render={(Activities) => (
            <Activities
              turn={turn}
              renderItem={(item) =>
                item.id !== failureItemId && renderHarnessItem(item)
              }
            />
          )}
        />
      )}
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
      {stopped && !hasFinalAnswer && retryHandler && (
        <RetryTurnButton onRetry={retryHandler} />
      )}
      {terminal &&
        !stopped &&
        !hasFinalAnswer &&
        !failureItemId &&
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
}
