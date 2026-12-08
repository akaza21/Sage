import {
  AgentChatRuntime,
  acpProjectionStoreFor,
  loadOpenAgentInEditor,
  loadRendererRecreationPacket,
  preloadMarkdown,
} from "../../features/chat";
import {
  dispatchActivateTab,
  readWorkbenchNavigationSnapshot,
  useActiveTabId,
  useHarnesses,
  useSelectedHarnessId,
  useWorkbenchTabs,
} from "../../app/workbenchReads";
import { currentShownAgentChatId } from "./shownAgentChat";
import { isAgentArtifactTabKind } from "../../shared/state/workbenchWindowMode";
import {
  Activity,
  memo,
  useEffect,
  useState,
  useCallback,
  type ComponentProps,
} from "react";
import { AgentChatRuntimeContext } from "./AgentChatRuntimeContext";
import BodyView from "./AgentWorkbenchBodyView";
import { registerAgentWorkbenchSlots } from "../registerAgentWorkbenchSlots";

registerAgentWorkbenchSlots();
preloadMarkdown();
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
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const harnesses = useHarnesses();
  const selectedHarnessId = useSelectedHarnessId();
  const activeTab = tabs.find((tab) => tab.id === activeTabId);
  const selectedHarness = harnesses.find(
    (harness) => harness.id === selectedHarnessId,
  );
  const admitted = Boolean(
    visible &&
    activeTabId &&
    activeTab?.kind === "chat" &&
    selectedHarness?.id === "codex" &&
    selectedHarness.transport === "acp" &&
    selectedHarness.source !== "development" &&
    selectedHarness.installState === "available" &&
    selectedHarness.bindingId === "codex-app-server",
  );
  useEffect(() => {
    if (!admitted) return;
    let cancelled = false;
    let release: (() => void) | undefined;
    void loadRendererRecreationPacket().then((m) => {
      if (!cancelled) release = m.mountRendererRecreationPacketCollector();
    });
    return () => {
      cancelled = true;
      release?.();
    };
  }, [admitted]);
  const openArtifactInEditor = useCallback(
    async (tabId: string) => {
      const before = readWorkbenchNavigationSnapshot();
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
        const { openAgentInEditor } = await loadOpenAgentInEditor();
        const session = await openAgentInEditor({
          kind: "artifact",
          owner: { projectId, chatId, sessionId },
          tabId,
        });
        if (session) return;
      }
      await dispatchActivateTab(tabId);
      const after = readWorkbenchNavigationSnapshot();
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
