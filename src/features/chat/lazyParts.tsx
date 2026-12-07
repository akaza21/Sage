import { lazyParts } from "../../ui/lazyPartsFactory";
import type { ComponentProps } from "react";
import type * as PermissionPromptChunk from "./acp/controls/PermissionPrompt";
import type * as UserInputChunk from "./acp/controls/UserInputPrompt";
import type * as TranscriptChunk from "./transcript/TranscriptInteractions";
import type { ChatSearchChunk } from "../chatSearch";
import { featureLoaders } from "../../shared/state/featureAdapters";
import type * as HandoffChunk from "./conversation/ChatHandoffDialog";
import type * as LegacyTranscriptChunk from "./transcript/ChatLegacyTranscript";
import type * as QueuedChunk from "./composer/ComposerQueuedPrompts";
import type * as GoalChunk from "./conversation/BoundChatGoalControl";
import type * as AttachmentsChunk from "./composer/ComposerAttachments";
import type { HarnessSignInChunk } from "../harness";
import type * as ImportChunk from "./conversation/ImportedHistory";

export { lazyParts };
export { NoticePart } from "./lazy/noticePart";

export const ImportPart = lazyParts<typeof ImportChunk>(
  () => import("./conversation/ImportedHistory"),
);
export const HandoffPart = lazyParts<typeof HandoffChunk>(
  () => import("./conversation/ChatHandoffDialog"),
);
export const TranscriptPart = lazyParts<
  Omit<typeof TranscriptChunk, "openSideChat" | "readTranscriptQuote">
>(() => import("./transcript/TranscriptInteractions"));
export const ApprovalPart = lazyParts<typeof PermissionPromptChunk>(
  () => import("./acp/controls/PermissionPrompt"),
);
export const QuestionPart = lazyParts<typeof UserInputChunk>(
  () => import("./acp/controls/UserInputPrompt"),
);
export const HarnessSignInPart = lazyParts<HarnessSignInChunk>(
  () => featureLoaders.signIn() as Promise<HarnessSignInChunk>,
);
export const ChatSearchPart = lazyParts<ChatSearchChunk>(
  () => featureLoaders.chatSearch() as Promise<ChatSearchChunk>,
);
export const QueuedPart = lazyParts<typeof QueuedChunk>(
  () => import("./composer/ComposerQueuedPrompts"),
);
export function QueuedRows(
  props: ComponentProps<typeof QueuedChunk.ComposerQueuedPrompts>,
) {
  return props.prompts?.length ? (
    <QueuedPart part="ComposerQueuedPrompts" {...props} />
  ) : null;
}

export {
  HarnessNoticePart,
  LazyHarnessNotice,
} from "./commands/ComposerMenuLoading";

export const LegacyTranscriptPart = lazyParts<typeof LegacyTranscriptChunk>(
  () => import("./transcript/ChatLegacyTranscript"),
);
export const GoalPart = lazyParts<typeof GoalChunk>(
  () => import("./conversation/BoundChatGoalControl"),
);
export const AttachmentsPart = lazyParts<
  Pick<typeof AttachmentsChunk, "ComposerAttachments">
>(() => import("./composer/ComposerAttachments"));
