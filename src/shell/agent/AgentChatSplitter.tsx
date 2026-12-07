import { useEffect, useRef, type RefObject } from "react";

import { Splitter } from "../../ui/Splitter";
import {
  AGENT_CHAT_SPLIT_MAX,
  AGENT_CHAT_SPLIT_MIN,
  clearAgentChatSplitPreview,
  previewAgentChatSplit,
  resizeAgentChatSplit,
} from "./agentChatSplit";
import { useAgentChatSplitStore } from "./agentChatSplitStore";
import { useSideChatState } from "../../shared/state/sideChatState";

function readLatestAgentSplit(persistentProjectId: string | null): number {
  return persistentProjectId
    ? (useAgentChatSplitStore.getState().persistentPair?.splitPercent ?? 50)
    : useSideChatState.getState().split;
}

export function AgentChatSplitter({
  panesRef,
  persistentProjectId = null,
}: {
  panesRef: RefObject<HTMLDivElement | null>;
  persistentProjectId?: string | null;
}) {
  const draft = useRef<number | null>(null);
  const splitterRef = useRef<HTMLDivElement | null>(null);
  const sideSplit = useSideChatState((state) => state.split);
  const persistentSplit = useAgentChatSplitStore(
    (state) => state.persistentPair?.splitPercent ?? 50,
  );
  const split = persistentProjectId ? persistentSplit : sideSplit;

  useEffect(() => {
    const panes = panesRef.current;
    return () => {
      if (draft.current === null) return;
      draft.current = null;
      clearAgentChatSplitPreview(
        panes,
        readLatestAgentSplit(persistentProjectId),
      );
    };
  }, [panesRef, persistentProjectId]);

  const setSplit = (value: number) => {
    const clamped = Math.min(
      AGENT_CHAT_SPLIT_MAX,
      Math.max(AGENT_CHAT_SPLIT_MIN, value),
    );
    if (persistentProjectId)
      useAgentChatSplitStore
        .getState()
        .setSplitPercent(persistentProjectId, clamped);
    else useSideChatState.setState({ split: clamped });
    return readLatestAgentSplit(persistentProjectId);
  };
  return (
    <Splitter
      ariaLabel="Resize chat panes"
      className="agent-chat-splitter"
      activeClassName="agent-chat-splitter--active"
      value={split}
      min={AGENT_CHAT_SPLIT_MIN}
      max={AGENT_CHAT_SPLIT_MAX}
      onPointerResize={(clientX, splitter) => {
        const panes = panesRef.current;
        const bounds = panes?.getBoundingClientRect();
        if (!panes || !bounds) return;
        const next = resizeAgentChatSplit({
          containerWidth: bounds.width,
          pointerOffset: clientX - bounds.left,
        });
        draft.current = next;
        splitterRef.current = splitter;
        previewAgentChatSplit(panes, splitter, next);
      }}
      onPointerResizeEnd={() => {
        const committed = draft.current;
        if (committed === null) return;
        draft.current = null;
        const applied = setSplit(committed);
        clearAgentChatSplitPreview(
          panesRef.current,
          applied !== committed ? applied : undefined,
          splitterRef.current,
        );
      }}
      onKeyResize={(key, large) => {
        const step = large ? 10 : 5;
        setSplit(
          key === "ArrowLeft"
            ? split - step
            : key === "ArrowRight"
              ? split + step
              : key === "Home"
                ? AGENT_CHAT_SPLIT_MIN
                : AGENT_CHAT_SPLIT_MAX,
        );
      }}
    />
  );
}
