import type { StoreApi } from "zustand";

import {
  MAX_QUEUED_CHAT_PROMPTS,
  validateChatComposerText,
  type QueuedChatPrompt,
} from "../domain/chatOwnership";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import type { WorkbenchState } from "./store";

const queueMutations = new Set<string>();

export async function persistQueuedChatPrompt(
  store: StoreApi<WorkbenchState>,
  chatId: string | undefined,
  bindingId: string,
  modelId: string | null,
): Promise<boolean> {
  const state = store.getState();
  const ownerId = chatId ?? state.activeTabId;
  const intent = ownerId ? state.captureChatOwnership(ownerId) : null;
  if (!intent) return false;
  const entry = state.chatUiById[intent.chatId];
  const text = (entry?.composerText ?? state.composerText).trim();
  const context = entry?.attachedContext ?? [];
  const queue = entry?.queuedPrompts ?? [];
  if ((!text && !context.length) || queue.length >= MAX_QUEUED_CHAT_PROMPTS)
    return false;
  validateChatComposerText(text);
  const ownerKey = `${intent.projectId}:${intent.chatId}:${intent.ownershipEpoch}`;
  if (queueMutations.has(ownerKey)) return false;
  queueMutations.add(ownerKey);
  const prompt: QueuedChatPrompt = {
    id: crypto.randomUUID(),
    text,
    attachedContext: context,
    bindingId,
    modelId,
    status: "saving",
  };
  store.setState((current) => {
    if (
      current.project?.id !== intent.projectId ||
      current.chatOwnershipEpoch !== intent.ownershipEpoch ||
      !current.chatUiById[intent.chatId]
    )
      return current;
    const owned = current.chatUiById[intent.chatId];
    return {
      chatUiById: {
        ...current.chatUiById,
        [intent.chatId]: {
          ...owned,
          queuedPrompts: [...(owned.queuedPrompts ?? []), prompt],
        },
      },
    };
  });
  try {
    await getWorkbenchPorts().project.replaceChatQueuedPrompts(
      intent.projectId,
      intent.chatId,
      [...queue, { ...prompt, status: "queued" }],
    );
    store.getState().clearChatComposer(intent, text, context);
    store.setState((latest) => {
      if (
        latest.project?.id !== intent.projectId ||
        latest.chatOwnershipEpoch !== intent.ownershipEpoch
      )
        return latest;
      const owned = latest.chatUiById[intent.chatId];
      if (!owned) return latest;
      return {
        chatUiById: {
          ...latest.chatUiById,
          [intent.chatId]: {
            ...owned,
            queuedPrompts: (owned.queuedPrompts ?? []).map((item) =>
              item.id === prompt.id ? { ...item, status: "queued" } : item,
            ),
          },
        },
      };
    });
    return true;
  } catch {
    store.setState((latest) => {
      if (
        latest.project?.id !== intent.projectId ||
        latest.chatOwnershipEpoch !== intent.ownershipEpoch
      )
        return latest;
      const owned = latest.chatUiById[intent.chatId];
      if (!owned) return latest;
      return {
        chatUiById: {
          ...latest.chatUiById,
          [intent.chatId]: {
            ...owned,
            queuedPrompts: (owned.queuedPrompts ?? []).filter(
              (item) => item.id !== prompt.id,
            ),
          },
        },
      };
    });
    const current = store.getState();
    current.setChatActionState(intent, {
      sending: current.chatUiById[intent.chatId]?.sending ?? false,
      error: "Could not save queued message.",
    });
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
  const state = store.getState();
  const ownerId = chatId ?? state.activeTabId;
  const intent = ownerId ? state.captureChatOwnership(ownerId) : null;
  if (!intent) return;
  const setStatus = (next: QueuedChatPrompt["status"]) => {
    store.setState((current) => {
      if (
        current.project?.id !== intent.projectId ||
        current.chatOwnershipEpoch !== intent.ownershipEpoch
      )
        return current;
      const owned = current.chatUiById[intent.chatId];
      if (!owned) return current;
      return {
        chatUiById: {
          ...current.chatUiById,
          [intent.chatId]: {
            ...owned,
            queuedPrompts: (owned.queuedPrompts ?? []).map((prompt) =>
              prompt.id === id ? { ...prompt, status: next } : prompt,
            ),
          },
        },
      };
    });
  };
  if (status !== "deleted") {
    if (status === "outcomeUnknown") {
      const ownerKey = `${intent.projectId}:${intent.chatId}:${intent.ownershipEpoch}`;
      const queue = state.chatUiById[intent.chatId]?.queuedPrompts ?? [];
      if (
        queueMutations.has(ownerKey) ||
        !queue.some((prompt) => prompt.id === id)
      )
        return;
      queueMutations.add(ownerKey);
      setStatus("saving");
      void getWorkbenchPorts()
        .project.replaceChatQueuedPrompts(
          intent.projectId,
          intent.chatId,
          queue.map((prompt) =>
            prompt.id === id ? { ...prompt, status } : prompt,
          ),
        )
        .then(() => setStatus(status))
        .catch(() => {
          setStatus(status);
          const current = store.getState();
          current.setChatActionState(intent, {
            sending: current.chatUiById[intent.chatId]?.sending ?? false,
            error: "Could not save the uncertain Steer state.",
          });
        })
        .finally(() => queueMutations.delete(ownerKey));
      return;
    }
    setStatus(status);
    return;
  }
  const ownerKey = `${intent.projectId}:${intent.chatId}:${intent.ownershipEpoch}`;
  if (queueMutations.has(ownerKey)) return;
  const queue = state.chatUiById[intent.chatId]?.queuedPrompts ?? [];
  if (!queue.some((prompt) => prompt.id === id)) return;
  queueMutations.add(ownerKey);
  store.setState((current) => {
    const owned = current.chatUiById[intent.chatId];
    if (!owned) return current;
    return {
      chatUiById: {
        ...current.chatUiById,
        [intent.chatId]: {
          ...owned,
          queuedPrompts: (owned.queuedPrompts ?? []).map((prompt) =>
            prompt.id === id ? { ...prompt, status: "deleting" } : prompt,
          ),
        },
      },
    };
  });
  void getWorkbenchPorts()
    .project.replaceChatQueuedPrompts(
      intent.projectId,
      intent.chatId,
      queue.filter((prompt) => prompt.id !== id),
    )
    .then(() => {
      store.setState((current) => {
        if (
          current.project?.id !== intent.projectId ||
          current.chatOwnershipEpoch !== intent.ownershipEpoch
        )
          return current;
        const owned = current.chatUiById[intent.chatId];
        if (!owned) return current;
        return {
          chatUiById: {
            ...current.chatUiById,
            [intent.chatId]: {
              ...owned,
              queuedPrompts: (owned.queuedPrompts ?? []).filter(
                (prompt) => prompt.id !== id,
              ),
            },
          },
        };
      });
    })
    .catch(() => {
      store.setState((current) => {
        if (
          current.project?.id !== intent.projectId ||
          current.chatOwnershipEpoch !== intent.ownershipEpoch
        )
          return current;
        const owned = current.chatUiById[intent.chatId];
        if (!owned) return current;
        return {
          chatUiById: {
            ...current.chatUiById,
            [intent.chatId]: {
              ...owned,
              queuedPrompts: (owned.queuedPrompts ?? []).map((prompt) =>
                prompt.id === id ? { ...prompt, status: "blocked" } : prompt,
              ),
            },
          },
        };
      });
      const current = store.getState();
      current.setChatActionState(intent, {
        sending: current.chatUiById[intent.chatId]?.sending ?? false,
        error: "Could not remove queued message.",
      });
    })
    .finally(() => queueMutations.delete(ownerKey));
}
