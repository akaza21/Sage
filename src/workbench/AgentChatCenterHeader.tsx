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
  return (
    <div
      className={`agent-chat-center__header${paneIds ? " agent-chat-center__header--panes" : ""}${split ? " agent-chat-center__header--split" : ""}`}
      style={
        split
          ? {
              gridTemplateColumns: `minmax(0, ${splitPercent}fr) minmax(0, ${
                100 - splitPercent
              }fr)`,
            }
          : undefined
      }
    >
      {symmetricSplit ? (
        paneIds.map((id, index) => (
          <AgentTaskHeader
            key={id}
            tab={tabs.find((tab) => tab.id === id) ?? null}
            chatCount={chatCount}
            showNewChat={index === 0 ? navigationCollapsed : false}
            snapshot={id === focusedId ? focusedSnapshot : backgroundSnapshot}
            sessionChrome={sessionChromeById[id]}
            focused={id === focusedId}
            split
            onSwapSplit={index === 0 ? onSwapSplit : undefined}
            onCloseSplit={onCloseSplit ? () => onCloseSplit(id) : undefined}
          />
        ))
      ) : (
        <>
          {taskId ? (
            <AgentTaskHeader
              key="task"
              tab={tabs.find((tab) => tab.id === taskId) ?? null}
              chatCount={chatCount}
              showNewChat={navigationCollapsed}
              snapshot={
                taskId === focusedId ? focusedSnapshot : backgroundSnapshot
              }
              sessionChrome={sessionChromeById[taskId]}
              focused={split && taskId === focusedId}
              collapsedOtherTab={collapsedOtherTab}
              onSwitchCollapsed={onSwitchCollapsed}
              onCloseCollapsedSplit={onCloseCollapsedSplit}
              splitPickerSignal={splitPickerSignal}
            />
          ) : null}
          {paneIds && hasSideChat ? (
            <AgentSplitChatPickerPart part="AgentSideChatHeaders" {...props} />
          ) : null}
        </>
      )}
    </div>
  );
}
