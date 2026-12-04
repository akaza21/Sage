import { useLayoutEffect, type ReactNode } from "react";
import { ArrowLeft, ChevronRight, MessageSquare } from "../ui/leanIcons";
import { ChevronLeft } from "../ui/leanIconNodesLazy";

import {
  AgentChatOwnerScopeContext,
  pinAgentChatOwner,
} from "../app/agentChatOwner";
import {
  clearEditorReviewSession,
  openReviewFileDiff,
  reviewFilesForScope,
  useEditorReviewScopeStore,
} from "../app/editorReviewScopeStore";
import { useWorkbenchStore } from "../app/store";
import { sameResource } from "../domain/resourceIdentity";
import type { WorkbenchTab } from "../domain/workbench";

export function EditorDiffReviewCanvas({
  tab,
  onOpenAgent,
  children,
}: {
  tab: WorkbenchTab;
  onOpenAgent: () => void;
  children: ReactNode;
}) {
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const { session, togglePopover } = useEditorReviewScopeStore();
  const activeSession =
    session && projectId && session.projectId === projectId ? session : null;
  const chatId = activeSession?.chatId ?? null;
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
  const byRes = tab.resource
    ? files.findIndex((f) => sameResource(f.resource, tab.resource))
    : -1;
  const currentIndex =
    byRes >= 0
      ? byRes
      : activeSession.activePath
        ? files.findIndex(
            (f) => f.resource.relativePath === activeSession.activePath,
          )
        : -1;
  const positionText =
    total > 0
      ? currentIndex >= 0
        ? `${currentIndex + 1} of ${total}`
        : `${total} files`
      : "0 files";

  const stepTo = (index: number) => {
    const target = files[index];
    if (target) void openReviewFileDiff(target);
  };

  const handleBackToAgent = () => {
    const returnChatId = activeSession.chatId;
    clearEditorReviewSession();
    onOpenAgent();
    const s = useWorkbenchStore.getState();
    if (s.tabs.some((c) => c.id === returnChatId && c.kind === "chat"))
      void s.activateTab(returnChatId);
  };

  const popoverOpen =
    activeSession.popoverMode === "floating" ||
    activeSession.popoverMode === "docked";

  return (
    <AgentChatOwnerScopeContext.Provider value>
      <div className="editor-diff-review-shell">
        <div
          className="editor-diff-review-bar"
          role="region"
          aria-label="Chat diff review navigation"
        >
          <div className="editor-diff-review-bar__status">
            <span className="editor-diff-review-bar__label">
              Reviewing chat changes
            </span>
            <span className="editor-diff-review-bar__sep" aria-hidden="true">
              ·
            </span>
            <span className="editor-diff-review-bar__count">
              {positionText}
            </span>
          </div>
          <div className="editor-diff-review-bar__actions">
            <div
              className="editor-diff-review-bar__stepper"
              role="group"
              aria-label="Step through reviewed files"
            >
              <button
                type="button"
                className="editor-diff-review-bar__btn"
                aria-label="Previous changed file"
                disabled={total <= 1 || currentIndex === 0}
                onClick={() =>
                  total &&
                  stepTo(currentIndex > 0 ? currentIndex - 1 : total - 1)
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
                  total <= 1 || (currentIndex >= 0 && currentIndex >= total - 1)
                }
                onClick={() =>
                  total &&
                  stepTo(
                    currentIndex >= 0 && currentIndex < total - 1
                      ? currentIndex + 1
                      : 0,
                  )
                }
              >
                <span>Next</span>
                <ChevronRight size={14} aria-hidden="true" />
              </button>
            </div>
            <button
              type="button"
              className={`editor-diff-review-bar__btn${popoverOpen ? " editor-diff-review-bar__btn--active" : ""}`}
              aria-pressed={popoverOpen}
              aria-label="Toggle Agent chat popover"
              onClick={togglePopover}
            >
              <MessageSquare size={14} aria-hidden="true" />
              <span>Chat</span>
              {commentCount > 0 ? (
                <span
                  className="editor-diff-review-bar__badge"
                  aria-label={`${commentCount} attached comments`}
                >
                  {commentCount}
                </span>
              ) : null}
            </button>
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
