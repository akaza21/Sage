import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as HarnessNoticeChunk from "./HarnessDiscoveryNotice";
import { ArrowRightLeft } from "../../ui/leanIcons";
import type { ComponentProps } from "react";
import type * as ChatNavigationChunk from "./ChatNavigation";
import type * as PermissionPromptChunk from "./acp/PermissionPrompt";
import type * as UserInputChunk from "./acp/UserInputPrompt";
import type * as SessionNoticeChunk from "./acp/SessionNoticeStrip";
import type * as TranscriptChunk from "./TranscriptInteractions";
import type * as ChatSearchChunk from "../chatSearch/ChatSearchControl";
import type * as HandoffChunk from "./ChatHandoffDialog";
import type * as HandoffControlChunk from "./ChatHandoffControl";
import type * as LegacyTranscriptChunk from "./ChatLegacyTranscript";
import type * as QueuedChunk from "./ComposerQueuedPrompts";
import type * as EditSummaryChunk from "./acp/TurnEditSummary";
import type * as ComposerOptionsChunk from "./ComposerAddActions";
import type * as GoalChunk from "./BoundChatGoalControl";
import type * as AttachmentsChunk from "./ComposerAttachments";
import type * as CommandPanelChunk from "./ComposerCommandPanel";
import type * as HarnessSignInChunk from "../harness/HarnessSignInStatus";
import type * as ImportChunk from "./ImportedHistory";

export { lazyParts };

export const TranscriptPart = lazyParts<
  Omit<typeof TranscriptChunk, "openSideChat" | "readTranscriptQuote">
>(() => import("./TranscriptInteractions"));
export const NavigationPart = lazyParts<typeof ChatNavigationChunk>(
  () => import("./ChatNavigation"),
);
export const ImportPart = lazyParts<typeof ImportChunk>(
  () => import("./ImportedHistory"),
);
export const ApprovalPart = lazyParts<typeof PermissionPromptChunk>(
  () => import("./acp/PermissionPrompt"),
);
export const QuestionPart = lazyParts<typeof UserInputChunk>(
  () => import("./acp/UserInputPrompt"),
);
export const NoticePart = lazyParts<typeof SessionNoticeChunk>(
  () => import("./acp/SessionNoticeStrip"),
);
export const HarnessSignInPart = lazyParts<typeof HarnessSignInChunk>(
  () => import("../harness/HarnessSignInStatus"),
);
export const ChatSearchPart = lazyParts<typeof ChatSearchChunk>(
  () => import("../chatSearch/ChatSearchControl"),
);
export const HandoffPart = lazyParts<typeof HandoffChunk>(
  () => import("./ChatHandoffDialog"),
);
export const QueuedPart = lazyParts<typeof QueuedChunk>(
  () => import("./ComposerQueuedPrompts"),
);
export const EditSummaryPart = lazyParts<typeof EditSummaryChunk>(
  () => import("./acp/TurnEditSummary"),
);
export function QueuedRows(
  props: ComponentProps<typeof QueuedChunk.ComposerQueuedPrompts>,
) {
  return props.prompts?.length ? (
    <QueuedPart part="ComposerQueuedPrompts" {...props} />
  ) : null;
}

export const HarnessNoticePart = lazyParts<typeof HarnessNoticeChunk>(
  () => import("./HarnessDiscoveryNotice"),
);

export function LazyHarnessNotice(
  props: ComponentProps<typeof HarnessNoticeChunk.HarnessDiscoveryNotice>,
) {
  return <HarnessNoticePart part="HarnessDiscoveryNotice" {...props} />;
}

export const ComposerOptionsPart = lazyParts<
  Pick<
    typeof ComposerOptionsChunk,
    | "ComposerOptionsMenu"
    | "ListedHarnessModels"
    | "ComposerNoticeSurface"
    | "HarnessAccountMenu"
  >
>(() => import("./ComposerAddActions"));

const HandoffControlPart = lazyParts<typeof HandoffControlChunk>(
  () => import("./ChatHandoffControl"),
);
export const preloadChatHandoffControl = HandoffControlPart.preload;
// Until it loads, an invisible copy holds its place so the controls beside it
// never shift.
export function ChatHandoffControl(
  props: ComponentProps<typeof HandoffControlChunk.ChatHandoffControl>,
) {
  return (
    <HandoffControlPart
      part="ChatHandoffControl"
      {...props}
      fallback={
        <div className="handoff-control" style={{ visibility: "hidden" }}>
          <button
            className={props.menuItem ? "menu-item" : "button button--compact"}
            type="button"
            disabled
            tabIndex={-1}
            aria-hidden="true"
          >
            <ArrowRightLeft size={14} aria-hidden="true" />
            Hand off
          </button>
        </div>
      }
    />
  );
}

export const LegacyTranscriptPart = lazyParts<typeof LegacyTranscriptChunk>(
  () => import("./ChatLegacyTranscript"),
);
export const GoalPart = lazyParts<typeof GoalChunk>(
  () => import("./BoundChatGoalControl"),
);
export const AttachmentsPart = lazyParts<
  Pick<typeof AttachmentsChunk, "ComposerAttachments">
>(() => import("./ComposerAttachments"));
export const CommandPanelPart = lazyParts<
  Pick<
    typeof CommandPanelChunk,
    "LocalHostPopover" | "McpStatusPopover" | "ProviderUsagePopover"
  >
>(() => import("./ComposerCommandPanel"));
