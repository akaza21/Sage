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
import {
  applyFloatingBoxStyle,
  clampFloatingBox,
  FLOATING_DEFAULT_HEIGHT,
  FLOATING_DEFAULT_WIDTH,
  RESIZE_EDGES,
  resizeFloatingBox,
  resizeHandleStyle,
  type FloatingBox,
  type ResizeEdge,
} from "./editorChatPopoverResize";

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

const DEFAULT_BOX: FloatingBox = {
  x: 0,
  y: 0,
  w: FLOATING_DEFAULT_WIDTH,
  h: FLOATING_DEFAULT_HEIGHT,
};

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
  const [box, setBox] = useState<FloatingBox>(DEFAULT_BOX);
  const liveBoxRef = useRef<FloatingBox>(DEFAULT_BOX);
  const gestureRef = useRef<{
    pointerId: number;
    edge: ResizeEdge | null;
    startX: number;
    startY: number;
    origin: FloatingBox;
  } | null>(null);

  const syncBox = useCallback((next: FloatingBox) => {
    liveBoxRef.current = next;
    applyFloatingBoxStyle(cardRef.current, next);
  }, []);

  useLayoutEffect(() => {
    if (session?.popoverMode !== "floating") return;
    const clampNow = () =>
      setBox((prev) => {
        const next = clampFloatingBox(prev);
        liveBoxRef.current = next;
        return next;
      });
    clampNow();
    window.addEventListener("resize", clampNow);
    return () => window.removeEventListener("resize", clampNow);
  }, [session?.popoverMode]);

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

  const startGesture = (
    event: PointerEvent<HTMLElement>,
    edge: ResizeEdge | null,
  ) => {
    if (!isFloating || event.button !== 0) return;
    if (!edge && (event.target as HTMLElement).closest("button")) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const rect = cardRef.current?.getBoundingClientRect();
    const origin: FloatingBox = {
      x: liveBoxRef.current.x,
      y: liveBoxRef.current.y,
      w: rect?.width || liveBoxRef.current.w,
      h: rect?.height || liveBoxRef.current.h,
    };
    gestureRef.current = {
      pointerId: event.pointerId,
      edge,
      startX: event.clientX,
      startY: event.clientY,
      origin,
    };
  };

  const onGestureMove = (event: PointerEvent<HTMLElement>) => {
    const g = gestureRef.current;
    if (!g || g.pointerId !== event.pointerId) return;
    const dx = event.clientX - g.startX;
    const dy = event.clientY - g.startY;
    const next = g.edge
      ? resizeFloatingBox(g.origin, g.edge, dx, dy)
      : clampFloatingBox({
          ...g.origin,
          x: g.origin.x + dx,
          y: g.origin.y + dy,
        });
    syncBox(next);
  };

  const onGestureEnd = (event: PointerEvent<HTMLElement>) => {
    if (gestureRef.current?.pointerId === event.pointerId) {
      gestureRef.current = null;
      setBox(liveBoxRef.current);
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
        "--editor-chat-x": `${box.x}px`,
        "--editor-chat-y": `${box.y}px`,
        "--editor-chat-w": `${box.w}px`,
        "--editor-chat-h": `${box.h}px`,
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
        onPointerDown={(e) => startGesture(e, null)}
        onPointerMove={onGestureMove}
        onPointerUp={onGestureEnd}
        onPointerCancel={onGestureEnd}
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
                setBox((prev) => {
                  const next = clampFloatingBox({ ...prev, x: 0, y: 0 });
                  liveBoxRef.current = next;
                  return next;
                });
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
      {isFloating
        ? RESIZE_EDGES.map((edge) => (
            <div
              key={edge}
              className="editor-chat-popover__resize"
              data-resize-edge={edge}
              style={resizeHandleStyle(edge)}
              aria-hidden="true"
              onPointerDown={(e) => startGesture(e, edge)}
              onPointerMove={onGestureMove}
              onPointerUp={onGestureEnd}
              onPointerCancel={onGestureEnd}
            />
          ))
        : null}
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
