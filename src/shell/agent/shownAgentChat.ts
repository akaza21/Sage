import {
  readActiveTabId,
  readWorkbenchTabs,
  useActiveTabId,
  useWorkbenchTabs,
} from "../../app/workbenchReads";
// A side chat stands for its parent. The title bar and the chat history both
// read the shown chat through here, so they never disagree.

import {
  agentChatFocus,
  useAgentChatFocus,
} from "../../shared/state/agentChatOwner";
import {
  readDraftShownForChat,
  useDraftShownForChat,
} from "../state/selectors";
import {
  railChatIdIn,
  useSideChatState,
  type SideChatEntry,
} from "../../shared/state/sideChatState";
import {
  collectChatTabIds,
  focusedAgentChatId,
  type AgentCenterScanTab,
} from "../../shared/state/workbenchWindowMode";

function focusedRailChatId(input: {
  tabs: ReadonlyArray<AgentCenterScanTab>;
  activeTabId: string | null;
  agentFocusId: string | null;
  sides: readonly SideChatEntry[];
}): string | null {
  return railChatIdIn(
    input.sides,
    focusedAgentChatId(
      collectChatTabIds(input.tabs),
      input.activeTabId,
      input.agentFocusId,
    ),
  );
}

export function currentShownAgentChatId(): string | null {
  const id = focusedRailChatId({
    tabs: readWorkbenchTabs(),
    activeTabId: readActiveTabId(),
    agentFocusId: agentChatFocus(),
    sides: useSideChatState.getState().sides,
  });
  return readDraftShownForChat(id) ? null : id;
}

function useFocusedRailChatId(): string | null {
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const agentFocusId = useAgentChatFocus();
  const sides = useSideChatState((state) => state.sides);
  return focusedRailChatId({ tabs, activeTabId, agentFocusId, sides });
}

export function useDraftShown(): boolean {
  const id = useFocusedRailChatId();
  return useDraftShownForChat(id);
}

/** The shown chat, kept current for a component. */
export function useShownAgentChatId(): string | null {
  const id = useFocusedRailChatId();
  const draftShown = useDraftShownForChat(id);
  return draftShown ? null : id;
}
