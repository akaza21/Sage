import { useChatWorkbench, chatTransitionStore } from "./state/selectors";
import { createChatTransitionContext } from "../../app/chat/chatTransitions";
import { currentProjectLayout } from "../../app/project/projectProjection";
import { acpProjectionStoreFor } from "../../app/acp/acpProjectionRegistry";
import {
  nextProjectGeneration,
  validateTransitionIntent,
} from "../../app/project/projectIntent";
import type { TranscriptQuote } from "../../domain/transcriptQuote";
import type { ProjectTransitionResult } from "../../domain/workbench";
import { quoteContext } from "./transcript/transcriptSelection";
import {
  confirmedComposerModel,
  inheritComposerModel,
} from "./harness-controls/inheritedComposerModel";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import {
  invokeChatTransition,
  getConfirmCloseSideChat,
  type SideChatTransitionCommand,
} from "./api/chatApi";
import {
  MAX_SIDE_CHATS,
  SIDE_CHAT_SPLIT,
  useSideChatState,
  type SideChatEntry,
} from "../../shared/state/sideChatState";

/**
 * Rust owns the lifecycle; the first send starts a new session, requiring no
 * fork capability.
 */
let pending = false;
/** Fixtures lack Rust preferences; native uses settings. */
let confirmInBrowser = true;
let replacement: { parent: string; quote: TranscriptQuote } | null = null;

function rememberSideChat(side: SideChatEntry) {
  const sides = useSideChatState
    .getState()
    .sides.filter((entry) => entry.projectId !== side.projectId);
  if (sides.length >= MAX_SIDE_CHATS)
    throw new Error("Up to eight projects may own a side chat");
  useSideChatState.setState({
    sides: [...sides, side],
    split: SIDE_CHAT_SPLIT,
    pairedId: side.id,
  });
}

async function applyTransition(
  result: ProjectTransitionResult,
  expected: number,
) {
  validateTransitionIntent(result, expected);
  if (!result.committed)
    throw new Error(result.recoveryError ?? "Side chat change did not commit");
  const context = createChatTransitionContext(
    chatTransitionStore.setState,
    chatTransitionStore.getState,
  );
  const generation = nextProjectGeneration(
    useChatWorkbench.getState().projectGeneration,
  );
  useChatWorkbench.setState({ projectGeneration: generation });
  const snapshot =
    result.snapshot ??
    (await getWorkbenchPorts().project.getBootstrapSnapshot());
  if (snapshot.transitionEpoch !== result.transitionEpoch)
    throw new Error("Side chat projection has a different owner epoch");
  await context.applyProjection(snapshot, generation);
  return snapshot;
}

/** Failed IPC may commit: adopt only an authoritative snapshot with exactly one expected tab transition. */
async function nativeTransition(
  command: SideChatTransitionCommand,
  args: Record<string, unknown>,
  expected: number,
  committed: (tabs: readonly { id: string }[]) => boolean,
): Promise<ProjectTransitionResult> {
  try {
    return await invokeChatTransition(command, args);
  } catch (error) {
    const snapshot = await getWorkbenchPorts().project.getBootstrapSnapshot();
    if (snapshot.transitionEpoch !== expected + 1 || !committed(snapshot.tabs))
      throw error;
    return {
      committed: true,
      transitionEpoch: snapshot.transitionEpoch,
      snapshot,
      recoveryError: null,
    };
  }
}

async function exclusive<T>(work: () => Promise<T>): Promise<T> {
  if (pending || useChatWorkbench.getState().projectTransitioning)
    throw new Error("Wait for the current project operation");
  pending = true;
  useChatWorkbench.setState({ projectTransitioning: true });
  try {
    return await work();
  } finally {
    pending = false;
    useChatWorkbench.setState({ projectTransitioning: false });
  }
}

export async function openSideChat(
  parentChatId: string,
  quote: TranscriptQuote,
) {
  const state = useChatWorkbench.getState();
  const layout = currentProjectLayout(state);
  if (!layout) throw new Error("Open a project before starting a side chat");
  const existing = useSideChatState
    .getState()
    .sides.find((entry) => entry.projectId === layout.projectId);
  if (existing) {
    replacement = {
      parent:
        parentChatId === existing.id ? existing.parentChatId : parentChatId,
      quote,
    };
    try {
      await requestCloseSideChat(existing.id);
    } catch (error) {
      replacement = null;
      throw error;
    }
    return;
  }
  const source = acpProjectionStoreFor(parentChatId).getState().page;
  const session = source?.sessions.find(
    (entry) => entry.id === source.currentSessionId,
  );
  const parentUi = state.chatUiById[parentChatId];
  const harnessId = session
    ? state.harnesses.find(
        (harness) =>
          harness.transport === "acp" &&
          harness.bindingId === session.bindingId,
      )?.id
    : (parentUi?.harnessId ?? state.selectedHarnessId);
  const modelId =
    confirmedComposerModel(source?.sessionConfig)?.id ??
    session?.modelId ??
    parentUi?.modelId ??
    null;
  if (!harnessId) throw new Error("Select a harness before opening side chat");
  const expected = state.nativeTransitionEpoch;
  const ownershipEpoch = state.chatOwnershipEpoch;
  const id = await exclusive(async () => {
    const result = isTauriRuntime()
      ? await nativeTransition(
          "open_side_chat",
          {
            currentLayout: layout,
            parentChatId,
            expectedTransitionEpoch: expected,
          },
          expected,
          (tabs) =>
            tabs.some(
              (tab) =>
                tab.id.startsWith("side-") &&
                !layout.tabs.some((prior) => prior.id === tab.id),
            ),
        )
      : await getWorkbenchPorts().chat.createChat(layout, expected);
    if (useChatWorkbench.getState().chatOwnershipEpoch !== ownershipEpoch)
      throw new Error("Project changed while opening side chat");
    const snapshot = await applyTransition(result, expected);
    const created = snapshot.activeTabId;
    if (!created || layout.tabs.some((tab) => tab.id === created))
      throw new Error("Side chat was not created");
    rememberSideChat({
      id: created,
      projectId: layout.projectId,
      parentChatId,
    });
    inheritComposerModel(created, source?.sessionConfig, {
      startsOnModelId: modelId,
    });
    return created;
  });
  const current = useChatWorkbench.getState();
  const intent = current.captureChatOwnership(id);
  if (
    !intent ||
    !current.setChatHarnessSelection(intent, { harnessId, modelId }) ||
    !current.attachChatContext(intent, quoteContext(quote))
  )
    throw new Error("The selection could not be attached to this side chat");
}

export async function requestCloseSideChat(id: string) {
  const confirm = isTauriRuntime()
    ? await getConfirmCloseSideChat()
    : confirmInBrowser;
  if (confirm) useSideChatState.setState({ pendingClose: id });
  else await closeSideChat(id, false);
}

export function cancelCloseSideChat() {
  replacement = null;
  useSideChatState.setState({ pendingClose: null });
}

export async function closeSideChat(id: string, dontAskAgain: boolean) {
  const next = replacement;
  replacement = null;
  const state = useChatWorkbench.getState();
  const side = useSideChatState
    .getState()
    .sides.find((entry) => entry.id === id);
  if (!side || state.project?.id !== side.projectId)
    throw new Error(
      "Side chat owner changed; return to its project before closing",
    );
  const expected = state.nativeTransitionEpoch;
  await exclusive(async () => {
    if (isTauriRuntime()) {
      const result = await nativeTransition(
        "close_side_chat",
        {
          projectId: side.projectId,
          chatId: id,
          expectedTransitionEpoch: expected,
          dontAskAgain,
        },
        expected,
        (tabs) => !tabs.some((tab) => tab.id === id),
      );
      await applyTransition(result, expected);
    } else {
      const layout = currentProjectLayout(state);
      if (!layout) throw new Error("Open a project before closing side chat");
      await getWorkbenchPorts().project.persistProjectLayout(
        {
          ...layout,
          tabs: layout.tabs.filter((tab) => tab.id !== id),
          activeTabId: side.parentChatId,
        },
        expected,
      );
      useChatWorkbench.setState({
        tabs: state.tabs.filter((tab) => tab.id !== id),
        activeTabId: side.parentChatId,
      });
      if (dontAskAgain) confirmInBrowser = false;
    }
    useSideChatState.setState((current) => ({
      sides: current.sides.filter((entry) => entry.id !== id),
      pendingClose: null,
      pairedId: current.pairedId === id ? null : current.pairedId,
    }));
  });
  if (next) await openSideChat(next.parent, next.quote);
  else
    queueMicrotask(() =>
      document.getElementById(`prompt-${side.parentChatId}`)?.focus(),
    );
}
