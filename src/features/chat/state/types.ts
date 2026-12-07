import type { AcpCommandFailure } from "../../../domain/acp";
import type {
  AttachedContext,
  ImageAttachedContext,
} from "../../../domain/attachedContext";
import type { ChatHandoffIntent } from "../../../domain/chatHandoff";
import type {
  ChatComposerDraft,
  ChatOwnershipEntry,
  ChatOwnershipIntent,
} from "../../../domain/chatOwnership";
import type { SessionAccessMode } from "../../../domain/sessionAccessMode";
import type {
  ProjectLayoutRequest,
  WorkbenchTab,
} from "../../../domain/workbench";

export type CreateChatResult =
  | { status: "confirmed"; chatId: string }
  | { status: "confirmed-in-other-project" }
  | { status: "not-created" }
  | { status: "unconfirmed"; reconcile?: () => Promise<CreateChatResult> };

export type ChatRowAction = "archive" | "restore" | "delete";

export interface ChatRowError {
  projectId: string;
  chatId: string;
  action: ChatRowAction;
  message: string;
}

export type ChatActionReport = "row" | "workbench";

export interface ChatArchiveSlice {
  chatRowError: ChatRowError | null;
  archiveChat: (
    chatId: string,
    projectId?: string,
    report?: ChatActionReport,
  ) => Promise<boolean>;
  restoreChat: (
    chatId: string,
    projectId?: string,
    report?: ChatActionReport,
  ) => Promise<boolean>;
  /** Permanent; callers confirm first. */
  deleteChat: (chatId: string, projectId?: string) => Promise<boolean>;
  dismissChatRowError: () => void;
}

export interface ChatHandoffSlice {
  handoffChat: (intent: ChatHandoffIntent) => Promise<boolean>;
}

export interface ChatOwnershipSlice {
  chatOwnershipEpoch: number;
  chatUiById: Record<string, ChatOwnershipEntry>;
  chatError: string | null;
  captureChatOwnership: (
    chatId?: string,
    draft?: object,
  ) => ChatOwnershipIntent | null;
  setChatHarnessSelection: (
    intent: ChatOwnershipIntent,
    selection: { harnessId: string | null; modelId: string | null },
  ) => boolean;
  setChatComposer: (intent: ChatOwnershipIntent, text: string) => boolean;
  attachChatContext: (
    intent: ChatOwnershipIntent,
    context: AttachedContext,
  ) => boolean;
  detachChatContext: (
    intent: ChatOwnershipIntent,
    contextKey: string,
  ) => boolean;
  clearChatComposer: (
    intent: ChatOwnershipIntent,
    expectedPrompt: string,
    expectedContext: readonly AttachedContext[],
  ) => boolean;
  restoreChatComposer: (
    intent: ChatOwnershipIntent,
    prompt: string,
    context: readonly AttachedContext[],
  ) => boolean;
  setChatActionState: (
    intent: ChatOwnershipIntent,
    state: {
      sending: boolean;
      error: string | null;
      errorKind?: AcpCommandFailure["kind"] | null;
      errorUnavailableReason?: ChatOwnershipEntry["errorUnavailableReason"];
      errorBindingId?: string | null;
      errorReceivedAt?: number | null;
      modeError?: string | null;
      modeErrorOwner?: { sessionId: string; runtimeEpoch: string } | null;
      modeChanging?: boolean;
    },
  ) => boolean;
  setComposerText: (text: string) => void;
  sendPrompt: () => Promise<void>;
}

export type DraftCreation =
  | { status: "released" }
  | { status: "created"; chatId: string }
  | {
      status: "unconfirmed";
      chatId: string;
      reconcile: () => Promise<CreateChatResult>;
    };

/** A draft image's chip, with the file the created chat uploads. */
export type DraftImage = ImageAttachedContext & { file: File };

export interface NewChatDraft {
  /** Stable across immutable edits and project ownership recovery. */
  id: object;
  projectId: string | null;
  /** Undefined retains the owner project; null explicitly chooses no project. */
  targetProjectId?: string | null;
  text: string;
  /** Images for the first turn, at most MAX_PROMPT_IMAGES. They stay in the
   * WebView until the handoff uploads them into the created chat's composer. */
  images?: readonly DraftImage[];
  /** Names the draft's native file slot, released when the draft ends. */
  fileToken?: string;
  /** The slot's staged revision while it holds files, as the composer shows. */
  fileRevision?: string | null;
  harnessId: string | null;
  modelId: string | null;
  access: SessionAccessMode | null;
  effort: string | null;
  submission:
    | DraftCreation
    | { status: "submitting"; chatId: string; creation: DraftCreation };
  error: string | null;
}

interface NewChatDraftOpenOptions {
  /** Automatic continuity must not supersede a later explicit navigation. */
  requestFocus?: boolean;
}

export type PendingFirstSend =
  | { projectId: string | null; chatId: null; ownershipEpoch: number }
  | {
      projectId: string;
      chatId: string;
      ownershipEpoch: number;
      /** The text handed to the chat; a different composer text cancels. */
      text: string;
      /** Sent, and waiting for the session's catalog to run a command. */
      held?: true;
      /** The staged batch the draft's files moved to, sent with it. */
      staged?: { revision: string };
    };

export interface NewChatDraftSlice {
  agentCenter: "chat" | "draft";
  newChatDraft: NewChatDraft | null;
  draftFocusRequest: number;
  newChatDraftOpening: boolean;
  /** Cancellation permits one continuity open; failure requires user retry. */
  newChatDraftOpenOutcome: "cancelled" | "failed" | null;
  /** A first send waiting for its chat, then for that chat's page. */
  pendingFirstSend: PendingFirstSend | null;
  openNewChatDraft: (
    projectId?: string | null,
    options?: NewChatDraftOpenOptions,
  ) => Promise<unknown>;
  updateNewChatDraft: (
    patch: Partial<
      Pick<
        NewChatDraft,
        "text" | "images" | "access" | "effort" | "targetProjectId"
      >
    >,
  ) => void;
  selectDraftHarness: (harnessId: string) => Promise<void>;
  selectDraftModel: (modelId: string) => void;
  sendNewChatDraft: () => Promise<void>;
  reloadNewChatDraft: () => Promise<void>;
  discardNewChatDraft: () => void;
}

export interface ChatSlice {
  setChatProject: (
    targetProjectId: string | null,
    sourceLayout?: ProjectLayoutRequest,
    sourceComposer?: ChatComposerDraft,
  ) => Promise<void>;
  createChat: (
    projectId?: string | null,
    chatId?: string,
  ) => Promise<CreateChatResult>;
  pinChat: (chatId: string, projectId?: string) => Promise<void>;
  moveChat: (
    chatId: string,
    targetProjectId: string,
    sourceProjectId?: string,
  ) => Promise<void>;
  openRailChat: (projectId: string, chatId: string) => Promise<void>;
  activateChat: (
    chatId: string,
    requestedTabs?: WorkbenchTab[],
    submission?: PendingFirstSend,
  ) => Promise<void>;
  renameChat: (
    chatId: string,
    title: string,
    projectId?: string,
  ) => Promise<boolean>;
}
