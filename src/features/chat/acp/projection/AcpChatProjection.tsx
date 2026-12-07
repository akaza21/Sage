import { useEffect, type ReactNode } from "react";

import type { AcpChatPage } from "../../../../domain/acp";
import type { AgentArtifactOpenHandler } from "../../../../domain/agentArtifact";
import type { ProjectRootSummary } from "../../../../domain/workbench";
import { LazyModuleBoundary } from "../../../../ui/LazyModuleBoundary";
import {
  AcpAnnouncementRegions,
  type Announcement,
} from "./AcpAnnouncementRegions";
import "../activity/acp-activity-cards.css";
import "../activity/acp-activity-details.css";
import "../activity/acp-chat-activities.css";
import "../acp-chat.css";
import "../activity/acp-child-activity.css";
import { turnViews } from "../../home/newProjectChat";

type AcpChatProjectionProps = {
  page: AcpChatPage;
  active: boolean;
  focused?: boolean;
  onOpenResource?: AgentArtifactOpenHandler;
  onOpenInEditor?: AgentArtifactOpenHandler;
  hasEarlier?: boolean;
  loadingEarlier?: boolean;
  historyError?: string | null;
  onLoadEarlier?: () => void;
  projectRoots?: readonly Pick<ProjectRootSummary, "id" | "name" | "ordinal">[];
  retentionIncomplete?: boolean;
  onRetry?: () => void;
  onReviewChanges?: () => void;
  feedback?: Announcement | null;
  onFeedbackQueued?: (id: string) => void;
  emptyState?: ReactNode;
  editSummaryContainer?: HTMLElement | null;
};

const loadAcpChatPresentation = () => import("../AcpChatPresentation");
// Fork history renders inherited turns through this same chunk.
turnViews.load = loadAcpChatPresentation;

export function AcpChatProjection({
  page,
  active,
  focused = true,
  onOpenResource,
  onOpenInEditor,
  hasEarlier = false,
  loadingEarlier = false,
  historyError = null,
  onLoadEarlier,
  projectRoots = [],
  retentionIncomplete = false,
  onRetry,
  onReviewChanges,
  feedback,
  onFeedbackQueued,
  emptyState,
  editSummaryContainer,
}: AcpChatProjectionProps) {
  useEffect(() => {
    if (
      !active ||
      !focused ||
      !page.turns.some((t) =>
        t.items.some(
          (i) =>
            i.kind === "toolCall" &&
            i.payload.presentation.label === "_sage/browse",
        ),
      )
    )
      return;
    let cancelled = false;
    void import("../activity/dispatchBrowse").then(
      ({ dispatchBrowseFromAcpPage }) =>
        !cancelled && dispatchBrowseFromAcpPage(page),
    );
    return () => {
      cancelled = true;
    };
  }, [active, focused, page]);
  if (!active) return null;
  const canonicalRootId =
    projectRoots.length === 1 ? projectRoots[0]?.id : undefined;
  return (
    <section
      className="acp-chat-projection"
      aria-label={`Agent chat ${page.title}`}
      data-projection-revision={page.projectionRevision}
      data-project-id={page.projectId}
      data-chat-id={page.chatId}
      data-current-session-id={page.currentSessionId ?? ""}
      data-expected-resource-root-id={canonicalRootId}
    >
      <AcpAnnouncementRegions
        page={page}
        enabled={focused}
        feedback={feedback}
        onFeedbackQueued={onFeedbackQueued}
      />
      <h2 className="sr-only">{page.title}</h2>
      {page.turns.length === 0 && emptyState ? (
        emptyState
      ) : (
        <LazyModuleBoundary
          label="Chat history"
          load={loadAcpChatPresentation}
          render={(AcpChatPresentation) => (
            <AcpChatPresentation
              page={page}
              onOpenResource={onOpenResource}
              onOpenInEditor={onOpenInEditor}
              hasEarlier={hasEarlier}
              loadingEarlier={loadingEarlier}
              historyError={historyError}
              onLoadEarlier={onLoadEarlier}
              projectRoots={projectRoots}
              retentionIncomplete={retentionIncomplete}
              onRetry={onRetry}
              onReviewChanges={onReviewChanges}
              editSummaryContainer={editSummaryContainer}
            />
          )}
        />
      )}
    </section>
  );
}
