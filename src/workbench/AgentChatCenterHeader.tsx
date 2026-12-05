import type { AgentSessionChrome } from "../app/agentChatOwner";
import type { WorkbenchTab } from "../domain/workbench";
import type { ChatLiveSnapshot } from "../features/chat/acp/chatLiveSnapshot";
import { useAcpChatLiveSnapshot } from "../features/chat/acp/useAcpChatLiveSnapshot";
import { AgentTaskHeader } from "./AgentTaskHeader";
import { AgentSplitChatPickerPart } from "./agentTaskHeaderLazy";
import { isSideChatId } from "./sideChatState";

export interface AgentChatCenterHeaderProps {
  tabs: readonly WorkbenchTab[];
  paneIds: readonly string[] | null;
  focusedId: string | null;
  focusedSnapshot: ChatLiveSnapshot;
  chatCount: number;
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

export function AgentChatCenterHeader(props: AgentChatCenterHeaderProps) {
  const {
    tabs,
    paneIds,
    focusedId,
    focusedSnapshot,
    chatCount,
    sessionChromeById,
    splitPercent,
    navigationCollapsed,
    onSwapSplit,
    onCloseSplit,
    collapsedOtherTab,
    onSwitchCollapsed,
    onCloseCollapsedSplit,
    splitPickerSignal,
  } = props;
  const split = Boolean(paneIds && paneIds.length > 1);
  const hasSideChat = Boolean(paneIds?.some(isSideChatId));
  const symmetricSplit = split && !hasSideChat && paneIds !== null;
  const parentId = paneIds?.find((id) => !isSideChatId(id)) ?? null;
  const taskId = parentId ?? (!isSideChatId(focusedId) ? focusedId : null);
  const backgroundId = symmetricSplit
    ? (paneIds.find((id) => id !== focusedId) ?? "")
    : (taskId ?? "");
  const backgroundSnapshot = useAcpChatLiveSnapshot(
    backgroundId,
    Boolean(backgroundId && backgroundId !== focusedId),
  );
  const renderHeader = (
    id: string,
    extra: Partial<Parameters<typeof AgentTaskHeader>[0]>,
  ) => (
    <AgentTaskHeader
      key={id}
      tab={tabs.find((tab) => tab.id === id) ?? null}
      chatCount={chatCount}
      snapshot={id === focusedId ? focusedSnapshot : backgroundSnapshot}
      sessionChrome={sessionChromeById[id]}
      {...extra}
    />
  );
  return (
    <div
      className={`agent-chat-center__header${paneIds ? " agent-chat-center__header--panes" : ""}${split ? " agent-chat-center__header--split" : ""}`}
      style={
        split
          ? {
              gridTemplateColumns: `minmax(0, ${splitPercent}fr) minmax(0, ${100 - splitPercent}fr)`,
            }
          : undefined
      }
    >
      {symmetricSplit ? (
        paneIds.map((id, index) =>
          renderHeader(id, {
            showNewChat: index === 0 ? navigationCollapsed : false,
            focused: id === focusedId,
            split: true,
            onSwapSplit: index === 0 ? onSwapSplit : undefined,
            onCloseSplit: onCloseSplit ? () => onCloseSplit(id) : undefined,
          }),
        )
      ) : (
        <>
          {taskId
            ? renderHeader(taskId, {
                showNewChat: navigationCollapsed,
                focused: split && taskId === focusedId,
                collapsedOtherTab,
                onSwitchCollapsed,
                onCloseCollapsedSplit,
                splitPickerSignal,
              })
            : null}
          {paneIds && hasSideChat ? (
            <AgentSplitChatPickerPart part="AgentSideChatHeaders" {...props} />
          ) : null}
        </>
      )}
    </div>
  );
}
