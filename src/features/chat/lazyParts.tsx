import { DeferredModuleSurface } from "../../ui/LazyModuleBoundary";
import type * as HarnessNoticeChunk from "./HarnessDiscoveryNotice";
import { ArrowRightLeft } from "../../ui/leanIcons";

import {
  Component,
  Suspense,
  useState,
  type ComponentProps,
  type ComponentType,
  type ReactNode,
} from "react";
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
import type * as SpacesChunk from "../../workbench/pinnedAppsLazy";

// eslint-disable-next-line @typescript-eslint/no-explicit-any -- keyed re-export of components
type AnyComponent = ComponentType<any>;
type Components = Record<string, AnyComponent>;

class PartLoadFailed extends Error {}

class PartLoadBoundary extends Component<
  { fallback: ReactNode; onLoadFailed?: () => void; children: ReactNode },
  { error?: unknown }
> {
  state: { error?: unknown } = {};
  static getDerivedStateFromError(error: unknown) {
    return { error };
  }
  componentDidCatch(error: unknown) {
    if (error instanceof PartLoadFailed) this.props.onLoadFailed?.();
  }
  render() {
    const { error } = this.state;
    if (error === undefined) return this.props.children;
    if (error instanceof PartLoadFailed) return this.props.fallback;
    throw error;
  }
}

export function lazyParts<Chunk extends Components>(
  load: () => Promise<Chunk>,
  unavailable?: Chunk,
) {
  let parts: Partial<
    Record<keyof Chunk, () => Promise<{ default: AnyComponent }>>
  > = {};
  let loaded: Chunk | null = null;
  let pending: Promise<Chunk> | null = null;
  // Mounts that fell back keep their fallback; the next mount loads again.
  let fellBack = false;
  const loadOnce = () =>
    (pending ??= load().then(
      (chunk) => (loaded = chunk),
      (error: unknown) => {
        pending = null;
        if (!unavailable) {
          parts = {};
          throw error;
        }
        fellBack = true;
        return unavailable;
      },
    ));
  function Part<K extends keyof Chunk & string>({
    part: partName,
    fallback = null,
    onLoadFailed,
    ...props
  }: {
    part: K;
    fallback?: ReactNode;
    onLoadFailed?: () => void;
  } & ComponentProps<Chunk[K]>) {
    const part: K = partName;
    const [Ready] = useState<AnyComponent | undefined>(() => {
      if (fellBack) {
        fellBack = false;
        parts = {};
      }
      return loaded?.[part];
    });
    if (Ready) return <Ready {...props} />;
    const loadPart = (parts[part] ??= () =>
      loadOnce().then(
        (chunk) => ({ default: chunk[part]! }),
        (error: unknown) => {
          throw new PartLoadFailed(`The ${part} part failed to load.`, {
            cause: error,
          });
        },
      ));
    return (
      <PartLoadBoundary fallback={fallback} onLoadFailed={onLoadFailed}>
        <Suspense fallback={fallback}>
          <DeferredModuleSurface
            load={loadPart}
            fallback={fallback}
            render={(Surface) => <Surface {...props} />}
          />
        </Suspense>
      </PartLoadBoundary>
    );
  }
  Part.preload = loadOnce;
  return Part;
}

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
  return (
    <HarnessNoticePart
      part="HarnessDiscoveryNotice"
      {...props}
      fallback={null}
    />
  );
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
    "McpStatusPopover" | "ProviderUsagePopover" | "LocalHostPopover"
  >
>(() => import("./ComposerCommandPanel"));
export const SpacesPart = lazyParts<typeof SpacesChunk>(
  () => import("../../workbench/pinnedAppsLazy"),
);
export function BrowserMenuPinControl(
  props: ComponentProps<typeof SpacesChunk.BrowserMenuPinItem>,
) {
  return (
    <SpacesPart
      part="BrowserMenuPinItem"
      {...props}
      fallback={
        <button role="menuitem" type="button" disabled>
          Pin to Spaces
        </button>
      }
    />
  );
}
