import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import {
  sessionAccessModeAvailability,
  sessionAccessModeCandidates,
  type SessionAccessModeCapability,
} from "../../../domain/sessionAccessMode";
/** Moves the draft's files to the created chat and resolves to the staged
 * batch its first turn names, if any; without a chat it undoes that move and
 * resolves to a notice when the files had to stay in the chat. */
export interface DraftFileHandoff {
  (chatId: string): Promise<{ revision: string } | undefined>;
  (): Promise<string>;
}

/**
 * Drafts register here as they load, so the send path carries none of their
 * code.
 */
export const chatAccessDraftPort: {
  spend?: (
    chatId: string,
    session: { id: string; bindingId: string },
  ) => Promise<void>;
  effort?: (
    scope: { chatId: string },
    bindingId: string,
    modelId: string | null,
  ) => { effort?: string };
  /** Lets go of the chat's thinking level draft once a session started with it. */
  spendEffort?: (chatId: string) => void;
  /** The new-chat draft's image handoff; registered with its first image. */
  uploadDraftImages?: (chatId?: string) => Promise<void>;
  /** The new-chat draft's file handoff; registered with its staging part. */
  handOffDraftFiles?: DraftFileHandoff;
} = {};

export function useSessionAccessSelection(
  bindingId: string | null | undefined,
  capabilities: readonly SessionAccessModeCapability[] | undefined,
) {
  const mode = useSessionAccessModeStore((state) =>
    bindingId ? state.modes[bindingId] : undefined,
  );
  const ready = useSessionAccessModeStore((state) => state.ready);
  const error = useSessionAccessModeStore((state) => state.error);
  const setMode = useSessionAccessModeStore((state) => state.setMode);
  const candidates = sessionAccessModeCandidates(capabilities);
  const effective = sessionAccessModeAvailability(mode, candidates).effective;
  return {
    ready,
    setMode,
    candidates,
    effective,
    reason: !ready
      ? "Permission mode could not be loaded."
      : (error ??
        (effective === null
          ? "Choose a supported access mode before sending."
          : null)),
  };
}
