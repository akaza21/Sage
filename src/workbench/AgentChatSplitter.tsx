import { useRef, type RefObject } from "react";

import { Splitter } from "../ui/Splitter";
import {
  AGENT_CHAT_SPLIT_MAX,
  AGENT_CHAT_SPLIT_MIN,
  resizeAgentChatSplit,
} from "./agentChatSplit";
import { useAgentChatSplitStore } from "./agentChatSplitStore";
import { useSideChatState } from "../shared/state/sideChatState";

const SPLIT_VAR = "--agent-chat-split";

export function AgentChatSplitter({
  panesRef,
  persistentProjectId = null,
}: {
  panesRef: RefObject<HTMLDivElement | null>;
  persistentProjectId?: string | null;
}) {
  const draft = useRef<number | null>(null);
  const sideSplit = useSideChatState((state) => state.split);
  const persistentSplit = useAgentChatSplitStore(
    (state) => state.persistentPair?.splitPercent ?? 50,
  );
  const split = persistentProjectId ? persistentSplit : sideSplit;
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
        splitter.setAttribute("aria-valuenow", String(next));
        panes.style.setProperty(SPLIT_VAR, `${next}%`);
        panes.style.gridTemplateColumns = `minmax(0,${next}fr) 8px minmax(0,${100 - next}fr)`;
      }}
      onPointerResizeEnd={() => {
        const committed = draft.current;
        if (committed === null) return;
        draft.current = null;
        panesRef.current?.style.removeProperty(SPLIT_VAR);
        setSplit(committed);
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
