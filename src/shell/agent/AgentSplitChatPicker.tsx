import { useEffect, type RefObject } from "react";
import { createPortal } from "react-dom";
import { useWorkbenchStore } from "../../app/store";
import { chatDisplayTitle } from "../../domain/chatTitle";
import {
  keymapBinding,
  matchesPlatformChord,
} from "../../domain/keymapRegistry";
import {
  ArrowRightLeft,
  Columns2,
  MessageSquare,
  Plus,
  X,
} from "../../ui/leanIcons";
import { MenuPopover } from "../../ui/MenuPopover";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import { useAcpChatLiveSnapshot } from "../../features/chat/acp/projection/useAcpChatLiveSnapshot";
import { TranscriptPart } from "../../features/chat/transcript/transcriptLazy";
import { AgentNavigationPart } from "./agentTaskHeaderLazy";
import { isSideChatId } from "../../shared/state/sideChatState";
import {
  isPersistentChatId,
  useAgentChatSplitStore,
  type PersistentChatSplit,
} from "./agentChatSplitStore";
import type { AgentSessionChrome } from "../../app/chat/agentChatOwner";
import type { WorkbenchTab } from "../../domain/workbench";
import type { ChatLiveSnapshot } from "../../features/chat/acp/projection/chatLiveSnapshot";

export function AgentSplitChatPicker({
  menuId,
  open,
  triggerRef,
  projectId,
  currentChatId,
  onDismiss,
}: {
  menuId: string;
  open: boolean;
  triggerRef: RefObject<HTMLButtonElement | null>;
  projectId: string;
  currentChatId: string;
  onDismiss: () => void;
}) {
  const tabs = useWorkbenchStore((s) => s.tabs);
  const busy = useWorkbenchStore((s) => s.projectTransitioning);
  const candidates = tabs
    .filter(
      (t) =>
        t.kind === "chat" && isPersistentChatId(t.id) && t.id !== currentChatId,
    )
    .slice(0, 12);

  const openTarget = (id: string) => {
    useAgentChatSplitStore
      .getState()
      .openChatToSide(projectId, currentChatId, id);
    void useWorkbenchStore.getState().activateTab(id);
    onDismiss();
  };

  const openNew = () => {
    if (busy) return;
    const split = useAgentChatSplitStore.getState();
    split.setPendingSplitOrigin(currentChatId);
    onDismiss();
    void useWorkbenchStore
      .getState()
      .createChat(projectId)
      .then((r) =>
        r.status === "confirmed"
          ? split.consumePendingSplitOrigin(projectId, r.chatId)
          : split.setPendingSplitOrigin(null),
      )
      .catch(() => split.setPendingSplitOrigin(null));
  };

  return (
    <MenuPopover
      id={menuId}
      open={open}
      triggerRef={triggerRef}
      ariaLabel="Open chat to the side"
      className="agent-split-picker"
      onDismiss={onDismiss}
    >
      <div className="menu-group-label">Open chat to the side</div>
      {candidates.length === 0 ? (
        <p className="menu-empty">No other chats in this project.</p>
      ) : (
        candidates.map((t) => (
          <button
            key={t.id}
            type="button"
            role="menuitem"
            className="menu-item"
            onClick={() => openTarget(t.id)}
          >
            <MessageSquare size={14} aria-hidden="true" />
            <span className="agent-split-picker__title">
              {chatDisplayTitle(t.title)}
            </span>
          </button>
        ))
      )}
      <div className="menu-separator" role="separator" />
      <button
        type="button"
        role="menuitem"
        className="menu-item"
        disabled={busy}
        onClick={openNew}
      >
        <Plus size={14} aria-hidden="true" />
        <span>New chat to the side</span>
      </button>
    </MenuPopover>
  );
}

export function AgentSplitPill({
  otherTitle,
  onSwitch,
  onClose,
}: {
  otherTitle: string;
  onSwitch?: () => void;
  onClose?: () => void;
}) {
  return (
    <div
      className="agent-split-pill"
      role="group"
      aria-label="Split chat switcher"
    >
      <button
        type="button"
        className="agent-split-pill__switch"
        aria-label={`Switch to split chat ${otherTitle}`}
        title={`Switch to ${otherTitle}`}
        onClick={onSwitch}
      >
        <Columns2 size={12} aria-hidden="true" />
        <span className="agent-split-pill__title">{otherTitle}</span>
        <ArrowRightLeft size={11} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="agent-split-pill__close"
        aria-label={`Close ${otherTitle} from split`}
        title="Close split"
        onClick={onClose}
      >
        <X size={11} aria-hidden="true" />
      </button>
    </div>
  );
}

export const AgentSplitSwapButton = ({ onSwap }: { onSwap: () => void }) => (
  <button
    type="button"
    className="agent-task-header__icon-btn"
    aria-label="Swap split chat panes"
    title="Swap split chat panes"
    onClick={onSwap}
  >
    <ArrowRightLeft size={14} aria-hidden="true" />
  </button>
);

export const AgentSplitCloseButton = ({
  title,
  onClose,
}: {
  title: string;
  onClose: () => void;
}) => (
  <button
    type="button"
    className="agent-task-header__icon-btn"
    aria-label={`Close ${title} from split`}
    title="Close from split"
    onClick={onClose}
  >
    <X size={14} aria-hidden="true" />
  </button>
);

export function AgentSplitRuntime({
  visible,
  projectId,
  projectName,
  toolbarNode,
  pair,
  chatIds,
  focusedId,
  displayedIds,
  onSwap,
  onClose,
}: {
  visible: boolean;
  projectId: string;
  projectName?: string;
  toolbarNode?: HTMLElement | null;
  pair: PersistentChatSplit;
  chatIds: readonly string[];
  focusedId: string | null;
  displayedIds: readonly string[];
  onSwap: () => void;
  onClose: (id: string) => void;
}) {
  useEffect(() => {
    const p = chatIds.includes(pair.primaryChatId);
    const s = chatIds.includes(pair.secondaryChatId);
    if (p && s) return;
    const survivor = p ? pair.primaryChatId : s ? pair.secondaryChatId : null;
    useAgentChatSplitStore.getState().clearChatSplit(projectId);
    if (survivor && useWorkbenchStore.getState().activeTabId !== survivor)
      void useWorkbenchStore.getState().activateTab(survivor);
  }, [chatIds, pair, projectId]);

  useEffect(() => {
    if (!visible) return;
    const focusPane = (i: 0 | 1) => {
      const id = displayedIds[i];
      if (!id) return;
      void useWorkbenchStore.getState().activateTab(id);
      const pane = document.querySelector<HTMLElement>(
        `.agent-chat-pane[data-chat-id="${CSS.escape(id)}"]`,
      );
      const ta = pane?.querySelector<HTMLTextAreaElement>("textarea");
      (ta && !ta.disabled ? ta : pane)?.focus();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        e.isComposing ||
        e.repeat ||
        document.querySelector("dialog[open]")
      )
        return;
      const apple = usesMetaModifier();
      const hit = (id: string) =>
        matchesPlatformChord(keymapBinding(id), e, apple);
      if (hit("agent.closeSplitChat") && focusedId) {
        e.preventDefault();
        onClose(focusedId);
      } else if (displayedIds.length === 2) {
        const idx = hit("agent.focusLeftPane")
          ? 0
          : hit("agent.focusRightPane")
            ? 1
            : -1;
        if (idx >= 0) {
          e.preventDefault();
          focusPane(idx as 0 | 1);
        }
      }
    };
    const onCmd = (e: Event) => {
      if (!(e instanceof CustomEvent)) return;
      if (e.detail === "swapSplitChat") onSwap();
      else if (e.detail === "closeSplitChat" && focusedId) onClose(focusedId);
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("sage:agent-command", onCmd);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("sage:agent-command", onCmd);
    };
  }, [displayedIds, focusedId, onClose, onSwap, visible]);
  return displayedIds.length > 1 && toolbarNode && projectName
    ? createPortal(
        <div
          className="agent-split-breadcrumb"
          title={`${projectName} · Split (2 chats)`}
        >
          <span>{projectName}</span>
          <span aria-hidden="true">·</span>
          <span>Split (2 chats)</span>
        </div>,
        toolbarNode,
      )
    : null;
}

export function AgentSideChatHeaders({
  paneIds,
  focusedId,
  focusedSnapshot,
  navigationCollapsed,
}: AgentChatCenterHeaderProps) {
  const ids = paneIds ?? [];
  const sideId = ids.find(isSideChatId) ?? null;
  const sideSnapshot = useAcpChatLiveSnapshot(
    sideId ?? "",
    Boolean(sideId) && sideId !== focusedId,
  );
  return ids.filter(isSideChatId).map((id) => (
    <div key={id} className="agent-chat-center__side-tab">
      {navigationCollapsed && ids.length === 1 ? (
        <AgentNavigationPart part="AgentNewChatButton" />
      ) : null}
      <TranscriptPart
        part="SideChatHeader"
        chatId={id}
        running={(id === focusedId ? focusedSnapshot : sideSnapshot).working}
      />
    </div>
  ));
}

export interface AgentChatCenterHeaderProps {
  tabs: readonly WorkbenchTab[];
  paneIds: readonly string[] | null;
  focusedId: string | null;
  focusedSnapshot: ChatLiveSnapshot;
  chatCount?: number;
  sessionChromeById: Readonly<Record<string, AgentSessionChrome>>;
  splitPercent: number;
  navigationCollapsed?: boolean;
  onSwapSplit?: () => void;
  onCloseSplit?: (closingChatId: string) => void;
  collapsedOtherTab?: WorkbenchTab | null;
  onSwitchCollapsed?: () => void;
  onCloseCollapsedSplit?: () => void;
  splitPickerSignal?: number;
}
