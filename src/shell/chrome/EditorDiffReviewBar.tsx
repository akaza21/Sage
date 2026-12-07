import { useLayoutEffect, type ReactNode } from "react";
import { ArrowLeft, ChevronRight, MessageSquare } from "../../ui/leanIcons";
import { ChevronLeft } from "../../ui/leanIconNodesLazy";

import {
  AgentChatOwnerScopeContext,
  pinAgentChatOwner,
} from "../../app/chat/agentChatOwner";
import {
  openReviewFileDiff,
  reviewFilesForScope,
  useEditorReviewScopeStore,
} from "../../app/editor/editorReviewScopeStore";
import { useWorkbenchStore } from "../../app/store";
import { sameResource } from "../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../domain/workbench";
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
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const { session, togglePopover } = useEditorReviewScopeStore();
  const activeSession =
    session && projectId && session.projectId === projectId ? session : null;
  const chatId = activeSession?.chatId ?? null;
  const chatTitle = useWorkbenchStore((s) => {
    if (!chatId) return "Agent chat";
    const raw = s.tabs.find((t) => t.id === chatId && t.kind === "chat")?.title;
    return raw?.replace(/^Chat: /, "") || "Agent chat";
  });
  const commentCount = useWorkbenchStore((s) =>
    chatId ? (s.chatUiById[chatId]?.attachedContext?.length ?? 0) : 0,
  );

  useLayoutEffect(() => {
    if (chatId) pinAgentChatOwner(chatId, chatId);
  }, [chatId]);

  if (!activeSession) return <>{children}</>;

  const scoped = reviewFilesForScope(activeSession, activeSession.scope);
  const files = scoped.length
    ? scoped
    : (activeSession.chatFiles ?? activeSession.files);
  const total = files.length;
  const inReviewSetIndex =
    tab?.resource && (tab.kind === "diff" || tab.kind === "file")
      ? files.findIndex((f) => sameResource(f.resource, tab.resource))
      : -1;

  const statusLabel =
    total === 0
      ? `From chat: ${chatTitle}`
      : inReviewSetIndex >= 0
        ? tab?.kind === "file"
          ? "Editing reviewed file"
          : "Reviewing chat changes"
        : "Chat review active";

  const positionText =
    total === 0
      ? null
      : inReviewSetIndex >= 0
        ? `${inReviewSetIndex + 1} of ${total}`
        : `${total} ${total === 1 ? "file" : "files"}`;

  const stepTo = (index: number) => {
    const target = files[index];
    if (target) void openReviewFileDiff(target);
  };

  const handleBackToAgent = () => {
    returnToAgentMode(projectId, onOpenAgent);
  };

  const popoverMode = activeSession.popoverMode;
  const popoverOpen = popoverMode === "floating" || popoverMode === "docked";
  const showChatButton = popoverMode !== "pill";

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
                  disabled={
                    total <= 1 ||
                    (inReviewSetIndex >= 0 && inReviewSetIndex === 0)
                  }
                  onClick={() =>
                    total &&
                    stepTo(
                      inReviewSetIndex > 0 ? inReviewSetIndex - 1 : total - 1,
                    )
                  }
                >
                  <ChevronLeft size={14} aria-hidden="true" />
                  <span>Prev</span>
                </button>
                <button
                  type="button"
                  className="editor-diff-review-bar__btn"
                  aria-label="Next changed file"
                  disabled={
                    total <= 1 ||
                    (inReviewSetIndex >= 0 && inReviewSetIndex >= total - 1)
                  }
                  onClick={() =>
                    total &&
                    stepTo(
                      inReviewSetIndex >= 0 && inReviewSetIndex < total - 1
                        ? inReviewSetIndex + 1
                        : 0,
                    )
                  }
                >
                  <span>Next</span>
                  <ChevronRight size={14} aria-hidden="true" />
                </button>
              </div>
            ) : null}
            {showChatButton ? (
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
              onClick={handleBackToAgent}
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
