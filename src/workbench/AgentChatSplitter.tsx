import type { RefObject } from "react";

import { Splitter } from "../ui/Splitter";
import {
  AGENT_CHAT_SPLIT_MAX,
  AGENT_CHAT_SPLIT_MIN,
  resizeAgentChatSplit,
} from "./agentChatSplit";
import { useAgentChatSplitStore } from "./agentChatSplitStore";
import { useSideChatState } from "../shared/state/sideChatState";

const clampSplit = (value: number) =>
  Math.min(AGENT_CHAT_SPLIT_MAX, Math.max(AGENT_CHAT_SPLIT_MIN, value));

export function AgentChatSplitter({
  panesRef,
  persistentProjectId = null,
}: {
  panesRef: RefObject<HTMLDivElement | null>;
  persistentProjectId?: string | null;
}) {
  const sideSplit = useSideChatState((state) => state.split);
  const persistentSplit = useAgentChatSplitStore(
    (state) => state.persistentPair?.splitPercent ?? 50,
  );
  const split = persistentProjectId ? persistentSplit : sideSplit;
  const setSplit = (value: number) => {
    const clamped = clampSplit(value);
    if (persistentProjectId) {
      useAgentChatSplitStore
        .getState()
        .setSplitPercent(persistentProjectId, clamped);
    } else {
      useSideChatState.setState({ split: clamped });
    }
  };
  return (
    <Splitter
      ariaLabel="Resize chat panes"
      className="agent-chat-splitter"
      activeClassName="agent-chat-splitter--active"
      value={split}
      min={AGENT_CHAT_SPLIT_MIN}
      max={AGENT_CHAT_SPLIT_MAX}
      onPointerResize={(clientX) => {
        const bounds = panesRef.current?.getBoundingClientRect();
        if (bounds)
          setSplit(
            resizeAgentChatSplit({
              containerWidth: bounds.width,
              pointerOffset: clientX - bounds.left,
            }),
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
