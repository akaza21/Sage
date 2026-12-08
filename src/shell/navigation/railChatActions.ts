import {
  dispatchActivateTab,
  readActiveTabId,
  readWorkbenchError,
  readWorkbenchNavigationSnapshot,
  subscribeWorkbenchStore,
  useActiveTabId,
  useOpenProjectId,
} from "../../app/workbenchReads";
import { useCallback, useEffect, useRef, useState } from "react";
import { usePinnedAgentChatOwner } from "../../shared/state/agentChatOwner";
import {
  dispatchArchiveChat,
  dispatchPinChat,
  dispatchRenameChat,
} from "../state/railLazySelectors";
import { markChatUnread } from "../../features/chat";
import {
  getActiveSplitSnapshot,
  loadAgentChatSplitStore,
  subscribeActiveSplitSnapshot,
  useActiveSplitSnapshot,
} from "../agent/agentChatSplit";
import {
  clearAgentRailUnread,
  markAgentRailUnread,
  setAgentRailArchiveUndo,
} from "./agentRailInteractions";

const HOVER_CARD_DELAY_MS = 500;

export function useRailHoverCard() {
  const [card, setCard] = useState<{
    chatId: string;
    row: DOMRect;
    shownAt: number;
  } | null>(null);
  const timer = useRef<number | null>(null);
  const hide = useCallback(() => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
    setCard((current) => (current === null ? null : null));
  }, []);
  useEffect(() => {
    if (!card) return;
    const events = ["scroll", "pointerdown", "contextmenu"] as const;
    events.forEach((ev) => window.addEventListener(ev, hide, true));
    window.addEventListener("blur", hide);
    let prev = readWorkbenchNavigationSnapshot();
    const unsubWorkbench = subscribeWorkbenchStore((state) => {
      if (
        state.activeTabId !== prev.activeTabId ||
        state.chatLayoutEpoch !== prev.chatLayoutEpoch ||
        state.project?.id !== prev.project?.id ||
        state.projectTransitioning !== prev.projectTransitioning
      )
        hide();
      prev = state;
    });
    let previousPair = getActiveSplitSnapshot().pair;
    const unsubSplit = subscribeActiveSplitSnapshot(() => {
      const nextPair = getActiveSplitSnapshot().pair;
      if (nextPair !== previousPair) {
        previousPair = nextPair;
        hide();
      }
    });
    return () => {
      events.forEach((ev) => window.removeEventListener(ev, hide, true));
      window.removeEventListener("blur", hide);
      unsubWorkbench();
      unsubSplit();
    };
  }, [card, hide]);
  useEffect(
    () => () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    },
    [],
  );
  const show = useCallback((chatId: string, row: HTMLElement) => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      timer.current = null;
      if (row.isConnected)
        setCard({
          chatId,
          row: row.getBoundingClientRect(),
          shownAt: Date.now(),
        });
    }, HOVER_CARD_DELAY_MS);
  }, []);
  return { card, show, hide };
}

export function markRailChatUnread(chatId: string) {
  markAgentRailUnread(chatId);
  void markChatUnread(chatId).then((ok) => !ok && clearAgentRailUnread(chatId));
}

export function archiveRailChatWithUndo(
  projectId: string,
  chatId: string,
  title: string,
) {
  void dispatchArchiveChat(chatId, projectId, "row").then(
    (ok) => ok && setAgentRailArchiveUndo({ projectId, chatId, title }),
  );
}

export function pinRailChat(projectId: string, chatId: string) {
  void dispatchPinChat(chatId, projectId);
}

export function useSplitMenuState(projectId: string, chatId: string) {
  const { pair } = useActiveSplitSnapshot();
  const sameProject = (useOpenProjectId() ?? undefined) === projectId;
  const activeTabId = useActiveTabId();
  const focused = usePinnedAgentChatOwner() ?? activeTabId;
  const inSplit = Boolean(
    sameProject &&
    pair?.projectId === projectId &&
    (pair.primaryChatId === chatId || pair.secondaryChatId === chatId),
  );
  const disabled = !inSplit && (!sameProject || !focused || chatId === focused);
  return {
    inSplit,
    disabled,
    title:
      !sameProject && !inSplit
        ? "Switch to this project to open side by side"
        : undefined,
    label: inSplit ? "Close split pane" : "Open to the side",
    run: () => {
      if (disabled) return;
      void loadAgentChatSplitStore().then(({ useAgentChatSplitStore }) => {
        const s = useAgentChatSplitStore.getState();
        if (inSplit) {
          const target = s.closeSplitSlot(projectId, chatId);
          if (target && readActiveTabId() === chatId) {
            void dispatchActivateTab(target);
          }
        } else {
          s.openChatToSide(projectId, focused!, chatId);
        }
      });
    },
  };
}

export function useRailChatRename(
  chatId: string,
  projectId: string,
  title: string,
  onDone: (chatId: string) => void,
) {
  const [draft, setDraft] = useState(title);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (error && !saving) inputRef.current?.focus();
  }, [error, saving]);
  const onSubmit = (event: { preventDefault(): void }) => {
    event.preventDefault();
    setError(null);
    setSaving(true);
    void dispatchRenameChat(chatId, draft, projectId).then((ok) => {
      if (ok) return onDone(chatId);
      setSaving(false);
      setError(readWorkbenchError() ?? "Chat rename could not be saved");
    });
  };
  return { draft, setDraft, saving, error, inputRef, onSubmit };
}
