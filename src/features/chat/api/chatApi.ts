import { invokeNative } from "../../../ports/nativeInvoke";
import type { ImageAttachedContext } from "../../../domain/attachedContext";
import type { ProjectTransitionResult } from "../../../domain/project";
import type { SideChatEntry } from "../../../shared/state/sideChatState";

/**
 * The chat feature's native commands (FE-16). Every chat module reaches the
 * desktop runtime through these typed calls; none calls `invokeNative`
 * directly. Each keeps the Rust command name and argument shape verbatim.
 */

// Read marks ---------------------------------------------------------------

export const readChatReadMarksNative = () =>
  invokeNative<unknown>("chat_read_marks");

export const markChatUnreadNative = (chatId: string) =>
  invokeNative<unknown>("chat_mark_unread", { chatId });

export const markChatReadNative = (chatId: string, readThrough: unknown) =>
  invokeNative<unknown>("chat_mark_read", { mark: { chatId, readThrough } });

// Rail footer --------------------------------------------------------------

export const getLocalHostInfo = () =>
  invokeNative<{ hostName?: string }>("get_local_host_info");

export const getAcpProviderUsage = () =>
  invokeNative<{ quotas?: unknown }>("get_acp_provider_usage");

// Composer images ----------------------------------------------------------

export interface ChatImageTarget {
  projectId: string;
  projectGeneration: number;
  chatId: string;
}

export const removeChatImageNative = (
  target: ChatImageTarget,
  artifactId: string,
) =>
  invokeNative<void>("remove_chat_image", {
    request: { ...target, artifactId },
  });

export const readChatImageThumbnailNative = (
  target: Omit<ChatImageTarget, "projectGeneration">,
  artifactId: string,
) =>
  invokeNative<ArrayBuffer>("read_chat_image_thumbnail", {
    request: { ...target, artifactId },
  });

export const uploadChatImageNative = (
  target: ChatImageTarget,
  image: { mediaType: string; dataBase64: string; label: string },
) =>
  invokeNative<ImageAttachedContext>("upload_chat_image", {
    request: { ...target, ...image },
  });

// Starred models -----------------------------------------------------------

export const setModelStarredNative = (
  bindingId: string,
  modelId: string,
  starred: boolean,
) =>
  invokeNative<string[]>("set_model_starred", { bindingId, modelId, starred });

export const getStarredModels = () =>
  invokeNative<Record<string, string[]>>("get_starred_models");

// Draft commands -----------------------------------------------------------

export const listDraftCommands = (
  harnessId: string,
  projectId: string | null,
) => invokeNative<unknown>("list_draft_commands", { harnessId, projectId });

// Side chats and chat transitions ------------------------------------------

export type SideChatTransitionCommand = "open_side_chat" | "close_side_chat";

/** A side chat transition that commits natively and returns its snapshot. */
export const invokeChatTransition = (
  command: SideChatTransitionCommand,
  args: Record<string, unknown>,
) => invokeNative<ProjectTransitionResult>(command, args);

export type ChatCleanupCommand =
  "delete_archived_chats" | "remove_project" | "delete_stale_chats";

export const invokeChatCleanup = (
  command: ChatCleanupCommand,
  args: {
    projectId?: string;
    cutoff?: number;
    expectedTransitionEpoch: number;
  },
) => invokeNative<ProjectTransitionResult>(command, args);

export const getConfirmCloseSideChat = () =>
  invokeNative<boolean>("get_confirm_close_side_chat");

export const listSideChats = () =>
  invokeNative<SideChatEntry[]>("list_side_chats");

// Voice --------------------------------------------------------------------

export interface VoiceCommandArgs {
  get_voice_status: undefined;
  write_voice_clipboard_fallback: { text: string };
  seal_voice_utterance: { id: string };
  stop_voice_input: { id: string; cancel: boolean };
  start_voice_input: { id: string };
}

export type VoiceCommand = keyof VoiceCommandArgs;

/**
 * The typed native port voice dictation streams through. Dictation takes it as
 * an injected dependency, so its tests fake this one seam.
 */
export type VoiceNativeInvoke = <
  T = void,
  C extends VoiceCommand = VoiceCommand,
>(
  command: C,
  args?: VoiceCommandArgs[C],
) => Promise<T>;

// Resolved per call, so a test that fakes the port sees its fake.
export function voiceNativeInvoke<
  T = void,
  C extends VoiceCommand = VoiceCommand,
>(command: C, args?: VoiceCommandArgs[C]): Promise<T> {
  return invokeNative<T>(command, args as Record<string, unknown> | undefined);
}

export const startVoiceModelDownloadNative = () =>
  invokeNative<void>("start_voice_model_download");

export const cancelVoiceModelDownloadNative = () =>
  invokeNative<void>("cancel_voice_model_download");
