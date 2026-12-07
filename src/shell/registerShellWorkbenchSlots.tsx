import { snapshotProjectionRevision } from "../app/snapshotProjection";
import { FileKindIcon } from "../features/files/explorer/FileKindIcon";
import { lazyParts } from "../ui/lazyPartsFactory";
import { registerFeatureAdapters } from "../shared/state/featureAdapters";
import {
  registerWorkbenchSlots,
  type BrowserMenuPinSlotProps,
  type SourceBranchListSlotProps,
} from "../shared/state/workbenchSlots";
import type * as BranchChunk from "./chrome/StatusBarDetails";
import type * as SpacesChunk from "./navigation/pinnedAppsLazy";

export const SpacesPart = lazyParts<typeof SpacesChunk>(
  () => import("./navigation/pinnedAppsLazy"),
);

const BranchPart = lazyParts<typeof BranchChunk>(
  () => import("./chrome/StatusBarDetails"),
);

function SourceBranchListSlot(props: SourceBranchListSlotProps) {
  return <BranchPart part="SourceBranchList" {...props} />;
}

function BrowserMenuPinControlSlot(props: BrowserMenuPinSlotProps) {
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

export function registerShellWorkbenchSlots(): void {
  registerWorkbenchSlots({
    FileKindIcon,
    SourceBranchList: SourceBranchListSlot,
    preloadBranchList: () => BranchPart.preload(),
    BrowserMenuPinControl: BrowserMenuPinControlSlot,
    preloadChatRowMenu: () => import("./navigation/ProjectChatActionPopover"),
    loadMermaidFigure: () => import("../features/chat/acp/turns/MermaidFigure"),
  });
  registerFeatureAdapters({
    diff: () => import("../features/diff/snapshotDiff"),
    chatEdit: () => import("../features/chat/acp/turns/chatEditSummary"),
    admission: async () => {
      const [admission, summary] = await Promise.all([
        import("../app/chat/agentDiffAdmission"),
        import("../features/chat/acp/turns/chatEditSummary"),
      ]);
      admission.setAgentEditSummaryProjector(summary.projectAgentEditSummary);
      return {
        snapshotProjectionRevision,
        selectedSnapshotIsCurrent: admission.selectedSnapshotIsCurrent,
      };
    },
    rename: () => import("../features/files/explorer/fileRenameResult"),
    chatRuntime: () => import("../features/chat/AgentChatRuntime"),
    history: () => import("../features/chat/conversation/ImportedHistory"),
    transcript: () =>
      import("../features/chat/transcript/TranscriptInteractions"),
    codeMirror: () =>
      import("../features/files/editor/CodeMirrorEditorRuntime"),
    textReplace: () => import("../features/files/editor/editorTextReplace"),
    signIn: () => import("../features/harness/HarnessSignInStatus"),
    downloads: () => import("../features/browser/BrowserDownloadsPanel"),
    mermaid: () => import("../features/artifacts/mermaidEngine"),
    chatSearch: () => import("../features/chatSearch/ChatSearchControl"),
    fieldMic: () => import("../features/chat/voice/FieldDictationMic"),
  });
}
