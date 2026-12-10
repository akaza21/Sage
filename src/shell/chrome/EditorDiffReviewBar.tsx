import { useOpenProjectId } from "../../app/workbenchReads";
import { useLayoutEffect, type ReactNode } from "react";
import { ArrowLeft, ChevronRight, MessageSquare } from "../../ui/leanIcons";
import { ChevronLeft } from "../../ui/leanIconNodesLazy";

import {
  AgentChatOwnerScopeContext,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import {
  openReviewFileDiff,
  useEditorReviewScopeStore,
} from "../../features/chat";
import {
  activeReviewSession,
  reviewChatTitle,
  reviewSessionFiles,
} from "./editorChatPopoverResize";
import {
  useChatAttachedContextCount,
  useChatTabTitle,
} from "../state/editorReviewSelectors";
import { sameResource } from "../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../domain/chat";
import { returnToAgentMode } from "../../shared/state/workbenchWindowMode";

export function EditorDiffReviewCanvas({
  tab,
  onOpenAgent,
  children,
}: {
  tab: WorkbenchTab | null;
  onOpenAgent: () => void;
  children: ReactNode;
}) {
  const projectId = useOpenProjectId();
  const { session, togglePopover } = useEditorReviewScopeStore();
  const activeSession = activeReviewSession(session, projectId);
  const chatId = activeSession?.chatId ?? null;
  const chatTitle = reviewChatTitle(useChatTabTitle(chatId));
  const commentCount = useChatAttachedContextCount(chatId);

  useLayoutEffect(() => {
    if (chatId) pinAgentChatOwner(chatId, chatId);
  }, [chatId]);

  if (!activeSession) return <>{children}</>;

  const files = reviewSessionFiles(activeSession);
  const total = files.length;
  const idx =
    tab?.resource && (tab.kind === "diff" || tab.kind === "file")
      ? files.findIndex((f) => sameResource(f.resource, tab.resource))
      : -1;

  const statusLabel =
    total === 0
      ? `From chat: ${chatTitle}`
      : idx >= 0
        ? tab?.kind === "file"
          ? "Editing reviewed file"
          : "Reviewing chat changes"
        : "Chat review active";

  const positionText =
    total === 0
      ? null
      : idx >= 0
        ? `${idx + 1} of ${total}`
        : `${total} ${total === 1 ? "file" : "files"}`;

  const stepTo = (index: number) => {
    if (files[index]) void openReviewFileDiff(files[index]);
  };

  const popoverMode = activeSession.popoverMode;
  const popoverOpen = popoverMode === "floating" || popoverMode === "docked";

  return (
    <AgentChatOwnerScopeContext.Provider value>
      <div className="editor-diff-review-shell">
        <div
          className="editor-diff-review-bar"
          role="region"
          aria-label="Chat diff review navigation"
        >
          <div className="editor-diff-review-bar__status">
            <span
              className="editor-diff-review-bar__label"
              title={total === 0 ? statusLabel : undefined}
            >
              {statusLabel}
            </span>
            {positionText ? (
              <>
                <span
                  className="editor-diff-review-bar__sep"
                  aria-hidden="true"
                >
                  ·
                </span>
                <span className="editor-diff-review-bar__count">
                  {positionText}
                </span>
              </>
            ) : null}
          </div>
          <div className="editor-diff-review-bar__actions">
            {total > 0 ? (
              <div
                className="editor-diff-review-bar__stepper"
                role="group"
                aria-label="Step through reviewed files"
              >
                <button
                  type="button"
                  className="editor-diff-review-bar__btn"
                  aria-label="Previous changed file"
                  disabled={total <= 1 || idx === 0}
                  onClick={() => stepTo(idx > 0 ? idx - 1 : total - 1)}
                >
                  <ChevronLeft size={14} aria-hidden="true" />
                  <span>Prev</span>
                </button>
                <button
                  type="button"
                  className="editor-diff-review-bar__btn"
                  aria-label="Next changed file"
                  disabled={total <= 1 || idx >= total - 1}
                  onClick={() =>
                    stepTo(idx >= 0 && idx < total - 1 ? idx + 1 : 0)
                  }
                >
                  <span>Next</span>
                  <ChevronRight size={14} aria-hidden="true" />
                </button>
              </div>
            ) : null}
            {popoverMode !== "pill" ? (
              <button
                type="button"
                className={`editor-diff-review-bar__btn${popoverOpen ? " editor-diff-review-bar__btn--active" : ""}`}
                aria-pressed={popoverOpen}
                aria-label="Toggle Agent chat popover"
                onClick={togglePopover}
              >
                <MessageSquare size={14} aria-hidden="true" />
                <span>{popoverMode === "closed" ? "Show Chat" : "Chat"}</span>
                {commentCount > 0 ? (
                  <span
                    className="editor-diff-review-bar__badge"
                    aria-label={`${commentCount} attached comments`}
                  >
                    {commentCount}
                  </span>
                ) : null}
              </button>
            ) : null}
            <button
              type="button"
              className="editor-diff-review-bar__btn editor-diff-review-bar__btn--back"
              onClick={() => returnToAgentMode(projectId, onOpenAgent)}
            >
              <ArrowLeft size={14} aria-hidden="true" />
              <span>Back to Agent</span>
            </button>
          </div>
        </div>
        <div className="editor-diff-review-shell__body">{children}</div>
      </div>
    </AgentChatOwnerScopeContext.Provider>
  );
}
