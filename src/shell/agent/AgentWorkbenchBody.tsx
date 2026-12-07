import { acpProjectionStoreFor } from "../../app/acp/acpProjectionRegistry";
import { useWorkbenchStore } from "../../app/store";
import { currentShownAgentChatId } from "./shownAgentChat";
import { isAgentArtifactTabKind } from "../../shared/state/workbenchWindowMode";
import {
  Activity,
  memo,
  useState,
  useCallback,
  type ComponentProps,
} from "react";
import AgentChatRuntime from "../../features/chat/AgentChatRuntime";
import { AgentChatRuntimeContext } from "./AgentChatRuntimeContext";
import BodyView from "./AgentWorkbenchBodyView";
import { registerAgentWorkbenchSlots } from "../registerAgentWorkbenchSlots";

registerAgentWorkbenchSlots();
const Presentation = memo(BodyView);

export default function AgentWorkbenchHost({
  visible = true,
  keepWarm = false,
  onEnterEditor,
  ...props
}: Omit<ComponentProps<typeof BodyView>, "onOpenArtifactInEditor"> & {
  visible?: boolean;
  keepWarm?: boolean;
  onEnterEditor: () => void;
}) {
  const [ids, setIds] = useState<readonly string[]>([]);
  const openArtifactInEditor = useCallback(
    async (tabId: string) => {
      const before = useWorkbenchStore.getState();
      if (
        before.projectTransitioning ||
        !before.tabs.some(
          (tab) => tab.id === tabId && isAgentArtifactTabKind(tab.kind),
        )
      )
        return;
      const projectId = before.project?.id ?? null;
      const chatId = currentShownAgentChatId();
      if (projectId && chatId) {
        const sessionId =
          acpProjectionStoreFor(chatId).getState().page?.currentSessionId ??
          null;
        const { openAgentInEditor } =
          await import("../../app/chat/openAgentInEditor");
        const session = await openAgentInEditor({
          kind: "artifact",
          owner: { projectId, chatId, sessionId },
          tabId,
        });
        if (session) return;
      }
      await before.activateTab(tabId);
      const after = useWorkbenchStore.getState();
      if (
        after.projectTransitioning ||
        after.projectGeneration !== before.projectGeneration ||
        after.activeTabId !== tabId
      )
        return;
      onEnterEditor();
    },
    [onEnterEditor],
  );

  return (
    <AgentChatRuntimeContext value={setIds}>
      <AgentChatRuntime ids={ids} visible={visible} keepWarm={keepWarm} />
      <Activity mode={visible ? "visible" : "hidden"}>
        <Presentation
          {...props}
          onOpenArtifactInEditor={openArtifactInEditor}
        />
      </Activity>
    </AgentChatRuntimeContext>
  );
}
