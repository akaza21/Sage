import type {
  SessionAccessMode,
  SessionAccessModeCapability,
} from "../domain/sessionAccessMode";
import { invokeNative, isTauriRuntime } from "./nativeInvoke";

/**
 * One chat's access (see `session_access.rs`). Loaded on demand, never on
 * the chat path.
 */
interface PersistedChatAccessDraft {
  chatId: string;
  bindingId: string;
  mode: SessionAccessMode;
  chosenAt: number;
}

interface AccessDowngradeNotice {
  chosen: SessionAccessMode;
  applied: SessionAccessMode;
  reason: "notAdmittedByHarness" | "fallbackToDefault";
}

interface ChatAccessView {
  effective: SessionAccessMode | null;
  candidates?: readonly SessionAccessModeCapability[];
  downgrade?: AccessDowngradeNotice | null;
}

export interface ChatAccessChanges {
  /** The chat's durable pre-session draft choice, or null if none. */
  getDraft?(chatId: string): Promise<PersistedChatAccessDraft | null>;
  /** Records or clears a pre-session draft choice (never grants permissive access). */
  setDraft?(
    chatId: string,
    bindingId: string,
    mode: SessionAccessMode | null,
  ): Promise<void>;
  /** Resolved Rust view-model access state, including any loud downgrade. */
  getView?(sessionId: string): Promise<ChatAccessView | null>;
  /** The chat's own mode, or null when it uses its harness default. */
  get(sessionId: string): Promise<unknown>;
  /**
   * Sets a mode that needs no confirmation; it replaces any other. Stepping
   * down from Full access or Auto stops a running turn, and says so.
   */
  set(
    sessionId: string,
    mode: SessionAccessMode,
  ): Promise<{ turnCancelled?: boolean } | null | undefined>;
  /** Opens a confirmation and returns the single-use token it expects. */
  prepare(
    sessionId: string,
    mode: SessionAccessMode,
  ): Promise<{ confirmToken: string }>;
  grant(
    sessionId: string,
    mode: SessionAccessMode,
    confirmToken: string,
  ): Promise<void>;
}

const native: ChatAccessChanges = {
  getDraft: (chatId) =>
    invokeNative("get_chat_draft_access", { request: { chatId } }),
  setDraft: (chatId, bindingId, mode) =>
    invokeNative("set_chat_draft_access", {
      request: { chatId, bindingId, mode },
    }),
  getView: (sessionId) =>
    invokeNative("get_chat_access_view", { request: { sessionId } }),
  get: (sessionId) =>
    invokeNative("get_chat_access", { request: { sessionId } }),
  set: (sessionId, mode) =>
    invokeNative("set_chat_access", { request: { sessionId, mode } }),
  prepare: (sessionId, mode) =>
    invokeNative("prepare_chat_access", { request: { sessionId, mode } }),
  grant: (sessionId, mode, confirmToken) =>
    invokeNative("grant_chat_access", {
      request: { sessionId, mode, confirmToken },
    }),
};

const desktopOnly = () =>
  Promise.reject(new Error("Chat access needs Sage desktop."));
const unavailable: ChatAccessChanges = {
  getDraft: () => Promise.resolve(null),
  setDraft: () => Promise.resolve(),
  getView: () => Promise.resolve(null),
  get: () => Promise.resolve(null),
  set: desktopOnly,
  prepare: desktopOnly,
  grant: desktopOnly,
};

export function chatAccessChanges(): ChatAccessChanges {
  return isTauriRuntime() ? native : unavailable;
}
