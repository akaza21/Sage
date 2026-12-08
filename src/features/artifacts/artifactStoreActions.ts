import {
  dispatchActivateTab,
  dispatchAttachChatContext,
  dispatchCaptureChatOwnership,
  dispatchSetChatComposer,
  readChatUiById,
} from "../../app/workbenchReads";
import {
  MAX_ATTACHED_CONTEXTS_PER_TURN,
  type ArtifactAnnotationContext,
} from "../../domain/attachedContext";
import type { ArtifactSummary } from "./types";
import { useChatArtifactsStore } from "../../shared/state/chatArtifactsStore";

const nextFrame = () =>
  new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));

const MAX_CHAT_ARTIFACTS = 32;
const MAX_CACHED_CHATS = 24;
const EMPTY_ARTIFACTS: readonly ArtifactSummary[] = [];

function sortArtifacts(list: readonly ArtifactSummary[]): ArtifactSummary[] {
  return [...list]
    .sort((a, b) => b.updatedAt - a.updatedAt || b.createdAt - a.createdAt)
    .slice(0, MAX_CHAT_ARTIFACTS);
}

function pruneChatCache(
  map: Record<string, readonly ArtifactSummary[]>,
  keepChatId: string,
): Record<string, readonly ArtifactSummary[]> {
  const keys = Object.keys(map);
  if (keys.length <= MAX_CACHED_CHATS) return map;
  const next: Record<string, readonly ArtifactSummary[]> = {};
  const recent = keys
    .filter((key) => key !== keepChatId)
    .slice(-(MAX_CACHED_CHATS - 1));
  for (const key of recent) next[key] = map[key];
  if (map[keepChatId]) next[keepChatId] = map[keepChatId];
  return next;
}

export function setChatArtifacts(
  chatId: string,
  artifacts: readonly ArtifactSummary[],
): void {
  const sorted = sortArtifacts(artifacts);
  useChatArtifactsStore.setState((state) => ({
    artifactsByChat: pruneChatCache(
      { ...state.artifactsByChat, [chatId]: sorted },
      chatId,
    ),
  }));
}

export function upsertChatArtifact(artifact: ArtifactSummary): void {
  useChatArtifactsStore.setState((state) => {
    const existing = state.artifactsByChat[artifact.chatId] ?? EMPTY_ARTIFACTS;
    const merged = existing.filter((item) => item.id !== artifact.id);
    merged.push(artifact);
    return {
      artifactsByChat: pruneChatCache(
        {
          ...state.artifactsByChat,
          [artifact.chatId]: sortArtifacts(merged),
        },
        artifact.chatId,
      ),
    };
  });
}

export function setArtifactOpenPreference(
  autoOpenArtifacts: boolean,
  loaded = true,
): void {
  useChatArtifactsStore.setState({
    autoOpenArtifacts,
    preferencesLoaded: loaded,
  });
}

export async function submitPromptToChat(
  chatId: string,
  prompt: string,
  options?: {
    contexts?: readonly ArtifactAnnotationContext[];
    onRestorePane?: () => void;
  },
): Promise<boolean> {
  await dispatchActivateTab(chatId);
  const intent = dispatchCaptureChatOwnership(chatId);
  if (!intent) return false;

  for (const ctx of (options?.contexts ?? []).slice(
    0,
    MAX_ATTACHED_CONTEXTS_PER_TURN,
  )) {
    dispatchAttachChatContext(intent, ctx);
  }

  const trimmed = prompt.trim();
  const existing = readChatUiById()[chatId]?.composerText ?? "";
  const finalText = existing.trim() ? existing : trimmed;
  if (finalText && !dispatchSetChatComposer(intent, finalText)) return false;

  options?.onRestorePane?.();
  const form = () =>
    document.querySelector<HTMLFormElement>(
      `.agent-chat-pane[data-chat-id="${CSS.escape(chatId)}"] form.composer`,
    );
  for (let frame = 0; frame < 120; frame += 1) {
    await nextFrame();
    const field = form()?.querySelector("textarea");
    if (!field || field.value === finalText) break;
  }
  const targetForm = form();
  if (!targetForm) return false;
  targetForm.requestSubmit();
  return true;
}
