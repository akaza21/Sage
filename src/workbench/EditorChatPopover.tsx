import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { createPortal } from "react-dom";
import { useStore } from "zustand";
import {
  Maximize2,
  MessageSquare,
  Minus,
  PanelRightClose,
  X,
} from "../ui/leanIcons";

import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import {
  AgentChatOwnerScopeContext,
  AgentSessionChromeContext,
  pinAgentChatOwner,
  releaseAgentChatOwner,
} from "../app/agentChatOwner";
import {
  clearEditorReviewSession,
  reviewFilesForScope,
  useEditorReviewScopeStore,
} from "../app/editorReviewScopeStore";
import { useWorkbenchStore } from "../app/store";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";

const loadChatSurface = () =>
  import("../features/chat/ChatSurface").then(({ ChatSurface }) => ({
    default: ChatSurface,
  }));

const noopPublishChrome = () => undefined;

const TERMINAL_TURN_STATES = new Set([
  "completed",
  "interrupted",
  "cancelled",
  "failed",
  "deliveryUnknown",
]);

const FLOATING_DEFAULT_WIDTH = 380;
const FLOATING_DEFAULT_HEIGHT = 480;
const EDGE_MARGIN = 12;
const TITLE_BAR_HEIGHT = 40;
const STATUS_BAR_HEIGHT = 24;

function clampFloatingOffset(
  x: number,
  y: number,
  cardWidth: number,
  cardHeight: number,
): { x: number; y: number } {
  if (typeof window === "undefined") return { x: 0, y: 0 };
  const maxLeftShift = Math.max(
    0,
    window.innerWidth - cardWidth - EDGE_MARGIN * 2,
  );
  const maxUpShift = Math.max(
    0,
    window.innerHeight -
      TITLE_BAR_HEIGHT -
      STATUS_BAR_HEIGHT -
      cardHeight -
      EDGE_MARGIN * 2,
  );
  return {
    x: Math.min(0, Math.max(-maxLeftShift, Math.round(x))),
    y: Math.min(0, Math.max(-maxUpShift, Math.round(y))),
  };
}

function EditorChatPopoverBody({ chatId }: { chatId: string }) {
  useLayoutEffect(() => {
    pinAgentChatOwner(chatId, chatId);
    return releaseAgentChatOwner;
  }, [chatId]);

  return (
    <AgentChatOwnerScopeContext.Provider value>
      <AgentSessionChromeContext.Provider value={noopPublishChrome}>
        <div className="editor-chat-popover__body" data-chat-id={chatId}>
          <LazyModuleBoundary<{ chatId: string }>
            label="Agent chat"
            load={loadChatSurface}
            render={(ChatSurface) => <ChatSurface chatId={chatId} />}
          />
        </div>
      </AgentSessionChromeContext.Provider>
    </AgentChatOwnerScopeContext.Provider>
  );
}

export function EditorChatPopover() {
  const session = useEditorReviewScopeStore((state) => state.session);
  const lastExpandedPopoverMode = useEditorReviewScopeStore(
    (state) => state.lastExpandedPopoverMode,
  );
  const setPopoverMode = useEditorReviewScopeStore(
    (state) => state.setPopoverMode,
  );
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const chatId = session?.chatId ?? null;
  const rawTitle = useWorkbenchStore(
    (state) =>
      (chatId
        ? state.tabs.find((tab) => tab.id === chatId && tab.kind === "chat")
            ?.title
        : null) ?? null,
  );
  const sending = useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.sending ?? false) : false,
  );
  const commentCount = useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.attachedContext?.length ?? 0) : 0,
  );
  const projectionStore = useMemo(
    () => acpProjectionStoreFor(chatId),
    [chatId],
  );
  const activeTurnRunning = useStore(projectionStore, (state) => {
    const page = state.page;
    if (!page || page.chatId !== chatId) return false;
    return page.turns.some(
      (turn) =>
        turn.sessionId === page.currentSessionId &&
        !TERMINAL_TURN_STATES.has(turn.state),
    );
  });

  useEffect(() => {
    if (session && projectId && session.projectId !== projectId) {
      clearEditorReviewSession();
    }
  }, [projectId, session]);

  useEffect(
    () => () => {
      queueMicrotask(() => {
        if (
          typeof document !== "undefined" &&
          document.querySelector(".workbench") &&
          !document.querySelector(".workbench--editor")
        ) {
          clearEditorReviewSession();
        }
      });
    },
    [],
  );

  const cardRef = useRef<HTMLElement>(null);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    originX: number;
    originY: number;
  } | null>(null);

  const clampCurrentOffset = useCallback((x: number, y: number) => {
    const rect = cardRef.current?.getBoundingClientRect();
    return clampFloatingOffset(
      x,
      y,
      rect?.width || FLOATING_DEFAULT_WIDTH,
      rect?.height || FLOATING_DEFAULT_HEIGHT,
    );
  }, []);

  useLayoutEffect(() => {
    if (session?.popoverMode !== "floating") return;
    const clampNow = () =>
      setOffset((prev) => clampCurrentOffset(prev.x, prev.y));
    clampNow();
    window.addEventListener("resize", clampNow);
    return () => window.removeEventListener("resize", clampNow);
  }, [clampCurrentOffset, session?.popoverMode]);

  if (
    !session ||
    !projectId ||
    session.projectId !== projectId ||
    session.popoverMode === "closed"
  ) {
    return null;
  }

  const title = rawTitle
    ? rawTitle.startsWith("Chat: ")
      ? rawTitle.slice(6)
      : rawTitle
    : "Agent chat";
  const working = sending || activeTurnRunning;
  const scopedFiles = reviewFilesForScope(session, session.scope);
  const fileCount =
    scopedFiles.length > 0
      ? scopedFiles.length
      : (session.chatFiles ?? session.files).length;

  if (session.popoverMode === "pill") {
    return (
      <div
        className="editor-chat-pill"
        role="region"
        aria-label="Agent chat minimized"
        data-popover-mode="pill"
      >
        <button
          type="button"
          className="editor-chat-pill__expand"
          aria-label={`Expand ${title}`}
          onClick={() => setPopoverMode(lastExpandedPopoverMode)}
        >
          <span
            className={`editor-chat-popover__dot${working ? " editor-chat-popover__dot--working" : ""}`}
            aria-hidden="true"
          />
          <MessageSquare size={13} aria-hidden="true" />
          <span className="editor-chat-pill__text">
            Chat · {fileCount} {fileCount === 1 ? "file" : "files"}
            {commentCount > 0
              ? ` · ${commentCount} ${commentCount === 1 ? "comment" : "comments"}`
              : ""}
          </span>
        </button>
        <button
          type="button"
          className="editor-chat-popover__icon-btn"
          aria-label="Dock chat to right"
          title="Dock to right edge"
          onClick={() => setPopoverMode("docked")}
        >
          <PanelRightClose size={13} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="editor-chat-popover__icon-btn"
          aria-label="Close chat popover"
          title="Close chat popover"
          onClick={() => setPopoverMode("closed")}
        >
          <X size={13} aria-hidden="true" />
        </button>
      </div>
    );
  }

  const isFloating = session.popoverMode === "floating";

  const onHeaderPointerDown = (event: PointerEvent<HTMLElement>) => {
    if (!isFloating || event.button !== 0) return;
    if ((event.target as HTMLElement).closest("button")) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originX: offset.x,
      originY: offset.y,
    };
  };

  const onHeaderPointerMove = (event: PointerEvent<HTMLElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const nextX = drag.originX + (event.clientX - drag.startX);
    const nextY = drag.originY + (event.clientY - drag.startY);
    setOffset(clampCurrentOffset(nextX, nextY));
  };

  const onHeaderPointerUp = (event: PointerEvent<HTMLElement>) => {
    if (dragRef.current?.pointerId === event.pointerId) {
      dragRef.current = null;
    }
  };

  const onPopoverKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape" && !event.defaultPrevented && isFloating) {
      event.preventDefault();
      setPopoverMode("pill");
    }
  };

  const floatingStyle: CSSProperties | undefined = isFloating
    ? ({
        "--editor-chat-x": `${offset.x}px`,
        "--editor-chat-y": `${offset.y}px`,
      } as CSSProperties)
    : undefined;

  const popoverNode = (
    <aside
      ref={cardRef}
      className={`editor-chat-popover editor-chat-popover--${session.popoverMode}`}
      style={floatingStyle}
      role="region"
      aria-label={`Agent chat: ${title}`}
      data-popover-mode={session.popoverMode}
      onKeyDown={onPopoverKeyDown}
    >
      <header
        className={`editor-chat-popover__header${isFloating ? " editor-chat-popover__header--draggable" : ""}`}
        onPointerDown={onHeaderPointerDown}
        onPointerMove={onHeaderPointerMove}
        onPointerUp={onHeaderPointerUp}
        onPointerCancel={onHeaderPointerUp}
      >
        <div className="editor-chat-popover__title-group">
          <span
            className={`editor-chat-popover__dot${working ? " editor-chat-popover__dot--working" : ""}`}
            aria-hidden="true"
          />
          <span className="editor-chat-popover__title" title={title}>
            {title}
          </span>
          {commentCount > 0 ? (
            <span className="editor-chat-popover__badge">
              {commentCount} {commentCount === 1 ? "comment" : "comments"}
            </span>
          ) : null}
        </div>
        <div className="editor-chat-popover__controls">
          {isFloating ? (
            <button
              type="button"
              className="editor-chat-popover__icon-btn"
              aria-label="Dock chat to right"
              title="Dock to right edge"
              onClick={() => setPopoverMode("docked")}
            >
              <PanelRightClose size={14} aria-hidden="true" />
            </button>
          ) : (
            <button
              type="button"
              className="editor-chat-popover__icon-btn"
              aria-label="Undock chat to floating card"
              title="Float card"
              onClick={() => {
                setOffset({ x: 0, y: 0 });
                setPopoverMode("floating");
              }}
            >
              <Maximize2 size={13} aria-hidden="true" />
            </button>
          )}
          <button
            type="button"
            className="editor-chat-popover__icon-btn"
            aria-label="Minimize chat to pill"
            title="Minimize to pill"
            onClick={() => setPopoverMode("pill")}
          >
            <Minus size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="editor-chat-popover__icon-btn"
            aria-label="Close chat popover"
            title="Close chat"
            onClick={() => setPopoverMode("closed")}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      </header>
      <EditorChatPopoverBody chatId={session.chatId} />
    </aside>
  );

  if (!isFloating && typeof document !== "undefined") {
    const dockTarget =
      document.querySelector(
        ".workbench--editor .workbench__body[data-editor-tools]",
      ) ?? document.querySelector(".workbench--editor .workbench__body");
    if (dockTarget) return createPortal(popoverNode, dockTarget);
  }
  return popoverNode;
}

export default EditorChatPopover;
