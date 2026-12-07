import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { useStore } from "zustand";
import { MessageSquare, Minus, PanelRightClose, X } from "../../ui/leanIcons";
import { PictureInPicture2 } from "../../ui/leanIconNodesLazy";

import { acpProjectionStoreFor } from "../../app/acp/acpProjectionRegistry";
import {
  AgentChatOwnerScopeContext,
  AgentSessionChromeContext,
  pinAgentChatOwner,
  releaseAgentChatOwner,
} from "../../app/chat/agentChatOwner";
import {
  clearEditorReviewSession,
  reviewFilesForScope,
  useEditorReviewScopeStore,
} from "../../app/editor/editorReviewScopeStore";
import { useWorkbenchStore } from "../../app/store";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import {
  edgeStyle,
  RESIZE_EDGES,
  useEditorChatResize,
} from "./editorChatPopoverResize";
import { registerAgentWorkbenchSlots } from "../registerAgentWorkbenchSlots";

registerAgentWorkbenchSlots();

const loadChatSurface = () =>
  import("../../features/chat/ChatSurface").then((m) => ({
    default: m.ChatSurface,
  }));

const noop = () => undefined;
const plural = (n: number, w: string) => `${n} ${n === 1 ? w : `${w}s`}`;
const TERMINAL_RE =
  /^(completed|interrupted|cancelled|failed|deliveryUnknown)$/;

function IconBtn({
  label,
  title = label,
  onClick,
  children,
}: {
  label: string;
  title?: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className="editor-chat-popover__icon-btn"
      aria-label={label}
      title={title}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

export function EditorChatPopover() {
  const { session, lastExpandedPopoverMode, setPopoverMode } =
    useEditorReviewScopeStore();
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const chatId = session?.chatId ?? null;
  const rawTitle = useWorkbenchStore(
    (s) =>
      (chatId
        ? s.tabs.find((t) => t.id === chatId && t.kind === "chat")?.title
        : null) ?? null,
  );
  const chatUi = useWorkbenchStore((s) =>
    chatId ? s.chatUiById[chatId] : undefined,
  );
  const commentCount = chatUi?.attachedContext?.length ?? 0;
  const projectionStore = useMemo(
    () => acpProjectionStoreFor(chatId),
    [chatId],
  );
  const working =
    useStore(projectionStore, ({ page }) =>
      Boolean(
        page?.chatId === chatId &&
        page.turns.some(
          (t) =>
            t.sessionId === page.currentSessionId && !TERMINAL_RE.test(t.state),
        ),
      ),
    ) || Boolean(chatUi?.sending);

  const open =
    session?.popoverMode === "floating" || session?.popoverMode === "docked";
  useLayoutEffect(() => {
    if (!chatId || !open) return;
    pinAgentChatOwner(chatId, chatId);
    return releaseAgentChatOwner;
  }, [chatId, open]);

  useEffect(() => {
    if (session && projectId && session.projectId !== projectId)
      clearEditorReviewSession();
  }, [projectId, session]);

  useEffect(
    () => () => {
      queueMicrotask(() => {
        if (
          typeof document !== "undefined" &&
          document.querySelector(".workbench:not(.workbench--editor)")
        )
          clearEditorReviewSession();
      });
    },
    [],
  );

  const cardRef = useRef<HTMLElement>(null);
  const rz = useEditorChatResize(session?.popoverMode, cardRef);

  if (
    !session ||
    !projectId ||
    session.projectId !== projectId ||
    session.popoverMode === "closed"
  ) {
    return null;
  }

  const title = rawTitle?.replace(/^Chat: /, "") || "Agent chat";
  const scopedFiles = reviewFilesForScope(session, session.scope);
  const fileCount =
    scopedFiles.length || (session.chatFiles ?? session.files).length;
  const dot = (
    <span
      className={`editor-chat-popover__dot${working ? " editor-chat-popover__dot--working" : ""}`}
      aria-hidden="true"
    />
  );

  const liveStatus = (
    <span
      className="sr-only"
      role="status"
      aria-live="polite"
      aria-atomic="true"
    >
      {working ? `${title}: Agent is working` : `${title}: Agent is idle`}
    </span>
  );

  if (session.popoverMode === "pill") {
    return (
      <div
        className="editor-chat-pill"
        role="region"
        aria-label="Agent chat minimized"
        data-popover-mode="pill"
      >
        {liveStatus}
        <button
          type="button"
          className="editor-chat-pill__expand"
          aria-label={`Expand ${title}`}
          onClick={() => setPopoverMode(lastExpandedPopoverMode)}
        >
          {dot}
          <MessageSquare size={13} aria-hidden="true" />
          <span className="editor-chat-pill__title" title={title}>
            {title}
          </span>
          {fileCount > 0 || commentCount > 0 ? (
            <span className="editor-chat-pill__meta">
              {fileCount > 0 ? ` · ${plural(fileCount, "file")}` : ""}
              {commentCount ? ` · ${plural(commentCount, "comment")}` : ""}
            </span>
          ) : null}
        </button>
        <IconBtn
          label="Dock chat to right"
          title="Dock to right edge"
          onClick={() => setPopoverMode("docked")}
        >
          <PanelRightClose size={13} aria-hidden="true" />
        </IconBtn>
        <IconBtn
          label="Close chat popover"
          onClick={() => setPopoverMode("closed")}
        >
          <X size={13} aria-hidden="true" />
        </IconBtn>
      </div>
    );
  }

  const isFloating = session.popoverMode === "floating";
  const isDocked = session.popoverMode === "docked";

  const popoverNode = (
    <aside
      ref={cardRef}
      className={`editor-chat-popover editor-chat-popover--${session.popoverMode}`}
      role="region"
      aria-label={`Agent chat: ${title}`}
      data-popover-mode={session.popoverMode}
      onKeyDown={(e) => {
        if (
          e.key === "Escape" &&
          !e.defaultPrevented &&
          (isFloating || isDocked)
        ) {
          e.preventDefault();
          setPopoverMode("pill");
          requestAnimationFrame(() => {
            document
              .querySelector<HTMLElement>(".editor-chat-pill__expand")
              ?.focus();
          });
        }
      }}
    >
      <header
        className={`editor-chat-popover__header${isFloating ? " editor-chat-popover__header--draggable" : ""}`}
        {...rz.dragProps(null)}
      >
        <div className="editor-chat-popover__title-group">
          {dot}
          {liveStatus}
          <span className="editor-chat-popover__title" title={title}>
            {title}
          </span>
          {commentCount > 0 ? (
            <span className="editor-chat-popover__badge">
              {plural(commentCount, "comment")}
            </span>
          ) : null}
        </div>
        <div className="editor-chat-popover__controls">
          {isFloating ? (
            <IconBtn
              label="Dock chat to right"
              title="Dock to right edge"
              onClick={() => {
                rz.toDocked();
                setPopoverMode("docked");
              }}
            >
              <PanelRightClose size={14} aria-hidden="true" />
            </IconBtn>
          ) : (
            <IconBtn
              label="Float chat card"
              title="Float chat card"
              onClick={() => {
                rz.toFloating();
                setPopoverMode("floating");
              }}
            >
              <PictureInPicture2 size={14} aria-hidden="true" />
            </IconBtn>
          )}
          <IconBtn
            label="Minimize chat to pill"
            title="Minimize to pill"
            onClick={() => setPopoverMode("pill")}
          >
            <Minus size={14} aria-hidden="true" />
          </IconBtn>
          <IconBtn
            label="Close chat popover"
            title="Close chat"
            onClick={() => setPopoverMode("closed")}
          >
            <X size={14} aria-hidden="true" />
          </IconBtn>
        </div>
      </header>
      <AgentChatOwnerScopeContext.Provider value>
        <AgentSessionChromeContext.Provider value={noop}>
          <div
            className="editor-chat-popover__body"
            data-chat-id={session.chatId}
          >
            <LazyModuleBoundary<{ chatId: string }>
              label="Agent chat"
              load={loadChatSurface}
              render={(ChatSurface) => <ChatSurface chatId={session.chatId} />}
            />
          </div>
        </AgentSessionChromeContext.Provider>
      </AgentChatOwnerScopeContext.Provider>
      {isDocked ? (
        <div
          className="editor-chat-popover__resize editor-chat-popover__dock-resize"
          style={{ top: 0, bottom: 0, left: -3, width: 7, cursor: "ew-resize" }}
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize docked chat panel"
          aria-valuenow={rz.dockWidth}
          aria-valuemin={280}
          aria-valuemax={rz.maxDockWidth}
          data-resize-edge="w"
          tabIndex={0}
          {...rz.dragProps("dock")}
          onKeyDown={rz.onDockKey}
        />
      ) : null}
      {isFloating
        ? RESIZE_EDGES.map((edge) =>
            edge === "nw" ? (
              <div
                key={edge}
                className="editor-chat-popover__resize"
                data-resize-edge={edge}
                style={edgeStyle(edge)}
                role="separator"
                tabIndex={0}
                aria-label="Resize floating chat card. Arrow keys resize, Shift+Arrow keys move, Home resets size and position."
                aria-valuenow={rz.width}
                aria-valuemin={300}
                aria-valuemax={rz.maxWidth}
                onKeyDown={rz.onFloatKey}
                {...rz.dragProps(edge)}
              />
            ) : (
              <div
                key={edge}
                className="editor-chat-popover__resize"
                data-resize-edge={edge}
                style={edgeStyle(edge)}
                aria-hidden="true"
                {...rz.dragProps(edge)}
              />
            ),
          )
        : null}
    </aside>
  );

  const dockTarget =
    !isFloating && typeof document !== "undefined"
      ? (document.querySelector(
          ".workbench--editor .workbench__body[data-editor-tools]",
        ) ?? document.querySelector(".workbench--editor .workbench__body"))
      : null;
  return dockTarget ? createPortal(popoverNode, dockTarget) : popoverNode;
}

export default EditorChatPopover;
