import { useLayoutEffect, useMemo, type ReactNode } from "react";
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

export interface EditorDiffReviewBarProps {
  currentIndex: number;
  total: number;
  popoverOpen: boolean;
  commentCount: number;
  onPrev: () => void;
  onNext: () => void;
  onToggleChat: () => void;
  onBackToAgent: () => void;
}

export function EditorDiffReviewBar({
  currentIndex,
  total,
  popoverOpen,
  commentCount,
  onPrev,
  onNext,
  onToggleChat,
  onBackToAgent,
}: EditorDiffReviewBarProps) {
  const positionText =
    total > 0 && currentIndex >= 0
      ? `${currentIndex + 1} of ${total}`
      : total > 0
        ? `${total} files`
        : "0 files";
  const prevDisabled = total <= 1 || currentIndex === 0;
  const nextDisabled =
    total <= 1 || (currentIndex >= 0 && currentIndex >= total - 1);

  return (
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
        <span className="editor-diff-review-bar__count">{positionText}</span>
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
            disabled={prevDisabled}
            onClick={onPrev}
          >
            <ChevronLeft size={14} aria-hidden="true" />
            <span>Prev</span>
          </button>
          <button
            type="button"
            className="editor-diff-review-bar__btn"
            aria-label="Next changed file"
            disabled={nextDisabled}
            onClick={onNext}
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
          onClick={onToggleChat}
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
          onClick={onBackToAgent}
        >
          <ArrowLeft size={14} aria-hidden="true" />
          <span>Back to Agent</span>
        </button>
      </div>
    </div>
  );
}

export function EditorDiffReviewCanvas({
  tab,
  onOpenAgent,
  children,
}: {
  tab: WorkbenchTab;
  onOpenAgent: () => void;
  children: ReactNode;
}) {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const session = useEditorReviewScopeStore((state) => state.session);
  const togglePopover = useEditorReviewScopeStore(
    (state) => state.togglePopover,
  );
  const activeSession =
    session && projectId && session.projectId === projectId ? session : null;
  const chatId = activeSession?.chatId ?? null;
  const commentCount = useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.attachedContext?.length ?? 0) : 0,
  );

  useLayoutEffect(() => {
    if (chatId) {
      pinAgentChatOwner(chatId, chatId);
    }
  }, [chatId]);

  const files = useMemo(() => {
    if (!activeSession) return [];
    const scoped = reviewFilesForScope(activeSession, activeSession.scope);
    return scoped.length > 0
      ? scoped
      : (activeSession.chatFiles ?? activeSession.files);
  }, [activeSession]);

  const activePath = activeSession?.activePath ?? null;
  const currentIndex = useMemo(() => {
    if (files.length === 0) return -1;
    if (tab.resource) {
      const byResource = files.findIndex((file) =>
        sameResource(file.resource, tab.resource),
      );
      if (byResource >= 0) return byResource;
    }
    if (activePath) {
      return files.findIndex(
        (file) => file.resource.relativePath === activePath,
      );
    }
    return -1;
  }, [activePath, files, tab.resource]);

  if (!activeSession) {
    return <>{children}</>;
  }

  const stepTo = (index: number) => {
    const target = files[index];
    if (target) {
      void openReviewFileDiff(target);
    }
  };

  const handlePrev = () => {
    if (files.length === 0) return;
    stepTo(currentIndex > 0 ? currentIndex - 1 : files.length - 1);
  };

  const handleNext = () => {
    if (files.length === 0) return;
    stepTo(
      currentIndex >= 0 && currentIndex < files.length - 1
        ? currentIndex + 1
        : 0,
    );
  };

  const handleBackToAgent = () => {
    const returnChatId = activeSession.chatId;
    clearEditorReviewSession();
    onOpenAgent();
    const state = useWorkbenchStore.getState();
    if (
      state.tabs.some(
        (candidate) =>
          candidate.id === returnChatId && candidate.kind === "chat",
      )
    ) {
      void state.activateTab(returnChatId);
    }
  };

  const popoverOpen =
    activeSession.popoverMode === "floating" ||
    activeSession.popoverMode === "docked";

  return (
    <AgentChatOwnerScopeContext.Provider value>
      <div className="editor-diff-review-shell">
        <EditorDiffReviewBar
          currentIndex={currentIndex}
          total={files.length}
          popoverOpen={popoverOpen}
          commentCount={commentCount}
          onPrev={handlePrev}
          onNext={handleNext}
          onToggleChat={togglePopover}
          onBackToAgent={handleBackToAgent}
        />
        <div className="editor-diff-review-shell__body">{children}</div>
      </div>
    </AgentChatOwnerScopeContext.Provider>
  );
}
