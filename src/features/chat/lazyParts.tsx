import { lazyParts } from "../../ui/lazyPartsFactory";
import type { ComponentProps } from "react";
import type * as PermissionPromptChunk from "./acp/PermissionPrompt";
import type * as UserInputChunk from "./acp/UserInputPrompt";
import type * as TranscriptChunk from "./TranscriptInteractions";
import type { ChatSearchChunk } from "../chatSearch";
import { featureLoaders } from "../../shared/state/featureAdapters";
import type * as HandoffChunk from "./ChatHandoffDialog";
import type * as LegacyTranscriptChunk from "./ChatLegacyTranscript";
import type * as QueuedChunk from "./ComposerQueuedPrompts";
import type * as GoalChunk from "./BoundChatGoalControl";
import type * as AttachmentsChunk from "./ComposerAttachments";
import type { HarnessSignInChunk } from "../harness";
import type * as ImportChunk from "./ImportedHistory";

export { lazyParts };
export { NoticePart } from "./lazy/noticePart";

export const ImportPart = lazyParts<typeof ImportChunk>(
  () => import("./ImportedHistory"),
);
export const HandoffPart = lazyParts<typeof HandoffChunk>(
  () => import("./ChatHandoffDialog"),
);
export const TranscriptPart = lazyParts<
  Omit<typeof TranscriptChunk, "openSideChat" | "readTranscriptQuote">
>(() => import("./TranscriptInteractions"));
export const ApprovalPart = lazyParts<typeof PermissionPromptChunk>(
  () => import("./acp/PermissionPrompt"),
);
export const QuestionPart = lazyParts<typeof UserInputChunk>(
  () => import("./acp/UserInputPrompt"),
);
export const HarnessSignInPart = lazyParts<HarnessSignInChunk>(
  () => featureLoaders.signIn() as Promise<HarnessSignInChunk>,
);
export const ChatSearchPart = lazyParts<ChatSearchChunk>(
  () => featureLoaders.chatSearch() as Promise<ChatSearchChunk>,
);
export const QueuedPart = lazyParts<typeof QueuedChunk>(
  () => import("./ComposerQueuedPrompts"),
);
export function QueuedRows(
  props: ComponentProps<typeof QueuedChunk.ComposerQueuedPrompts>,
) {
  return props.prompts?.length ? (
    <QueuedPart part="ComposerQueuedPrompts" {...props} />
  ) : null;
}

export { HarnessNoticePart, LazyHarnessNotice } from "./ComposerMenuLoading";

export const LegacyTranscriptPart = lazyParts<typeof LegacyTranscriptChunk>(
  () => import("./ChatLegacyTranscript"),
);
export const GoalPart = lazyParts<typeof GoalChunk>(
  () => import("./BoundChatGoalControl"),
);
export const AttachmentsPart = lazyParts<
  Pick<typeof AttachmentsChunk, "ComposerAttachments">
>(() => import("./ComposerAttachments"));
