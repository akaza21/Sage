import {
  useChatWorkbench,
  type ChatWorkbenchView,
  useChatHarnesses,
} from "./state/selectors";
import { useChatHarnessSelection } from "./harness-controls/useChatHarnessSelection";
import { useChatQueueState } from "./useChatQueueState";
import { useChatSurfaceModel } from "./useChatSurfaceModel";
import { useAcpChatActions } from "./acp";
import type ChatQueueExecution from "./ChatQueueExecution";
import { useProjectTransitioning } from "../../app/workbenchReads";

export default function ChatQueueRuntime({
  chatId,
  Execution,
}: {
  chatId?: string;
  Execution: typeof ChatQueueExecution;
}) {
  const { page, selectedHarnessId, selectedModelId, discoveryPhase } =
    useChatHarnessSelection(chatId);
  const queue = useChatQueueState(chatId, page);
  const owned = (state: ChatWorkbenchView) =>
    state.chatUiById[chatId ?? state.activeTabId ?? ""];
  const queuedTurnBarrier = useChatWorkbench(
    (state) => owned(state)?.queuedTurnBarrier ?? null,
  );
  const knownTurnOrder = useChatWorkbench(
    (state) => owned(state)?.knownTurnOrder ?? null,
  );
  const harnesses = useChatHarnesses();
  const projectTransitioning = useProjectTransitioning();
  const actions = useAcpChatActions(chatId);
  const { activeAcpTurn, actionBusy, canPrompt, useNativeAcp } =
    useChatSurfaceModel({
      harnesses,
      selectedHarnessId,
      selectedModelId,
      page,
      discoveryPhase,
      composerText: "",
      attachedContext: [],
      sending: actions.busy,
      chatError: actions.error,
      projectTransitioning,
      focused: false,
      acpActions: actions,
      sendPrompt: unusedSend,
    });
  return (
    <Execution
      {...queue}
      queuedTurnBarrier={queuedTurnBarrier}
      knownTurnOrder={knownTurnOrder}
      activeTurn={Boolean(activeAcpTurn)}
      actionBusy={actionBusy}
      projectTransitioning={projectTransitioning}
      canPrompt={canPrompt}
      useNativeAcp={useNativeAcp}
      page={page}
      submit={actions.submit}
    />
  );
}
const unusedSend = async () => undefined;
