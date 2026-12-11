import { create } from "zustand";
import {
  SESSION_ACCESS_MODES,
  type SessionAccessMode,
} from "../../../domain/sessionAccessMode";
import { chatAccessChanges } from "../../../ports/chatAccessChanges";
import { AcpDesktopError } from "../../../services/acpDesktopCommand";
import { chatAccessDraftPort } from "./chatAccessDraftPort";
import { applyChatAccessDraft } from "./sessionAccessActions";

export interface ChatAccessDraft {
  bindingId: string;
  mode: SessionAccessMode;
}

const MAX_DRAFTS = 32;

export const useChatAccessDrafts = create<{
  drafts: Readonly<Record<string, ChatAccessDraft>>;
}>(() => ({ drafts: {} }));

function withoutDraft(chatId: string) {
  const { [chatId]: _dropped, ...rest } = useChatAccessDrafts.getState().drafts;
  return rest;
}

export function draftChatAccess(chatId: string, draft: ChatAccessDraft | null) {
  const previous = useChatAccessDrafts.getState().drafts[chatId];
  const rest = withoutDraft(chatId);
  useChatAccessDrafts.setState({
    drafts: draft
      ? Object.fromEntries(
          [...Object.entries(rest), [chatId, draft] as const].slice(
            -MAX_DRAFTS,
          ),
        )
      : rest,
  });
  const bindingId = draft?.bindingId ?? previous?.bindingId;
  if (bindingId) {
    void chatAccessChanges()
      .setDraft?.(chatId, bindingId, draft?.mode ?? null)
      ?.catch(() => {});
  }
}

export async function loadChatAccessDraft(chatId: string): Promise<void> {
  if (useChatAccessDrafts.getState().drafts[chatId]) return;
  try {
    const persisted = await chatAccessChanges().getDraft?.(chatId);
    if (!persisted) return;
    const mode = SESSION_ACCESS_MODES.find((known) => known === persisted.mode);
    if (!mode || useChatAccessDrafts.getState().drafts[chatId]) return;
    const rest = withoutDraft(chatId);
    useChatAccessDrafts.setState({
      drafts: Object.fromEntries(
        [
          ...Object.entries(rest),
          [chatId, { bindingId: persisted.bindingId, mode }] as const,
        ].slice(-MAX_DRAFTS),
      ),
    });
  } catch {
    // Non-fatal: chat falls back to default binding access.
  }
}

function takeChatAccessDraft(
  chatId: string,
  bindingId: string,
): SessionAccessMode | null {
  const draft = useChatAccessDrafts.getState().drafts[chatId];
  if (!draft) return null;
  useChatAccessDrafts.setState({ drafts: withoutDraft(chatId) });
  return draft.bindingId === bindingId ? draft.mode : null;
}

/** Spends the draft into session 1 and clears durable storage once applied. */
async function spendChatAccessDraft(
  chatId: string,
  session: { id: string; bindingId: string },
): Promise<void> {
  const mode = takeChatAccessDraft(chatId, session.bindingId);
  if (!mode) return;
  if (await applyChatAccessDraft(session.id, mode)) {
    void chatAccessChanges()
      .setDraft?.(chatId, session.bindingId, null)
      ?.catch(() => {});
    return;
  }
  throw new AcpDesktopError({
    kind: "invalidRequest",
    message:
      "The chosen access was not given to this chat, so nothing was sent. Check its access and send again.",
  });
}

// A chat can hold a draft only once this module has loaded, so the send path
// reaches drafts through the port from then on.
chatAccessDraftPort.spend = spendChatAccessDraft;
