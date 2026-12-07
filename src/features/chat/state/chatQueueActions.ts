import type { StoreApi } from "zustand";

import {
  MAX_QUEUED_CHAT_PROMPTS,
  validateChatComposerText,
  type QueuedChatPrompt,
} from "../../../domain/chatOwnership";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import type { WorkbenchState } from "../../../app/storeTypes";

const queueMutations = new Set<string>();

type ChatIntent = NonNullable<
  ReturnType<WorkbenchState["captureChatOwnership"]>
>;

function resolveChatIntent(
  store: StoreApi<WorkbenchState>,
  chatId: string | undefined,
): { state: WorkbenchState; intent: ChatIntent; ownerKey: string } | null {
  const state = store.getState();
  const ownerId = chatId ?? state.activeTabId;
  const intent = ownerId ? state.captureChatOwnership(ownerId) : null;
  return intent
    ? {
        state,
        intent,
        ownerKey: `${intent.projectId}:${intent.chatId}:${intent.ownershipEpoch}`,
      }
    : null;
}

function updateOwnedQueue(
  store: StoreApi<WorkbenchState>,
  intent: ChatIntent,
  transform: (queue: readonly QueuedChatPrompt[]) => QueuedChatPrompt[],
  checkOwnership = true,
) {
  store.setState((current) => {
    if (
      checkOwnership &&
      (current.project?.id !== intent.projectId ||
        current.chatOwnershipEpoch !== intent.ownershipEpoch)
    )
      return current;
    const owned = current.chatUiById[intent.chatId];
    if (!owned) return current;
    return {
      chatUiById: {
        ...current.chatUiById,
        [intent.chatId]: {
          ...owned,
          queuedPrompts: transform(owned.queuedPrompts ?? []),
        },
      },
    };
  });
}

function reportQueueError(
  store: StoreApi<WorkbenchState>,
  intent: ChatIntent,
  error: string,
) {
  const current = store.getState();
  current.setChatActionState(intent, {
    sending: current.chatUiById[intent.chatId]?.sending ?? false,
    error,
  });
}

export async function persistQueuedChatPrompt(
  store: StoreApi<WorkbenchState>,
  chatId: string | undefined,
  bindingId: string,
  modelId: string | null,
): Promise<boolean> {
  const resolved = resolveChatIntent(store, chatId);
  if (!resolved) return false;
  const { state, intent, ownerKey } = resolved;
  const entry = state.chatUiById[intent.chatId];
  const text = (entry?.composerText ?? state.composerText).trim();
  const context = entry?.attachedContext ?? [];
  const queue = entry?.queuedPrompts ?? [];
  if (
    (!text && !context.length) ||
    queue.length >= MAX_QUEUED_CHAT_PROMPTS ||
    queueMutations.has(ownerKey)
  )
    return false;
  validateChatComposerText(text);
  queueMutations.add(ownerKey);
  const prompt: QueuedChatPrompt = {
    id: crypto.randomUUID(),
    text,
    attachedContext: context,
    bindingId,
    modelId,
    status: "saving",
  };
  updateOwnedQueue(store, intent, (items) => [...items, prompt]);
  try {
    await getWorkbenchPorts().project.replaceChatQueuedPrompts(
      intent.projectId,
      intent.chatId,
      [...queue, { ...prompt, status: "queued" }],
    );
    store.getState().clearChatComposer(intent, text, context);
    updateOwnedQueue(store, intent, (items) =>
      items.map((item) =>
        item.id === prompt.id ? { ...item, status: "queued" } : item,
      ),
    );
    return true;
  } catch {
    updateOwnedQueue(store, intent, (items) =>
      items.filter((item) => item.id !== prompt.id),
    );
    reportQueueError(store, intent, "Could not save queued message.");
    return false;
  } finally {
    queueMutations.delete(ownerKey);
  }
}

export function changeQueuedChatPrompt(
  store: StoreApi<WorkbenchState>,
  chatId: string | undefined,
  id: string,
  status: QueuedChatPrompt["status"] | "deleted",
): void {
  const resolved = resolveChatIntent(store, chatId);
  if (!resolved) return;
  const { state, intent, ownerKey } = resolved;
  const setStatus = (next: QueuedChatPrompt["status"], checkOwnership = true) =>
    updateOwnedQueue(
      store,
      intent,
      (items) =>
        items.map((prompt) =>
          prompt.id === id ? { ...prompt, status: next } : prompt,
        ),
      checkOwnership,
    );
  if (status !== "deleted" && status !== "outcomeUnknown") {
    setStatus(status);
    return;
  }
  const queue = state.chatUiById[intent.chatId]?.queuedPrompts ?? [];
  if (queueMutations.has(ownerKey) || !queue.some((prompt) => prompt.id === id))
    return;
  queueMutations.add(ownerKey);
  const nextQueue =
    status === "deleted"
      ? queue.filter((prompt) => prompt.id !== id)
      : queue.map((prompt) =>
          prompt.id === id ? { ...prompt, status } : prompt,
        );
  setStatus(status === "deleted" ? "deleting" : "saving", status !== "deleted");
  void getWorkbenchPorts()
    .project.replaceChatQueuedPrompts(
      intent.projectId,
      intent.chatId,
      nextQueue,
    )
    .then(() => {
      if (status === "deleted") {
        updateOwnedQueue(store, intent, (items) =>
          items.filter((prompt) => prompt.id !== id),
        );
      } else setStatus(status);
    })
    .catch(() => {
      setStatus(status === "deleted" ? "blocked" : status);
      reportQueueError(
        store,
        intent,
        status === "deleted"
          ? "Could not remove queued message."
          : "Could not save the uncertain Steer state.",
      );
    })
    .finally(() => queueMutations.delete(ownerKey));
}
