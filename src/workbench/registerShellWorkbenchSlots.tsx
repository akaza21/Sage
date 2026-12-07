import { FileKindIcon } from "../features/files/FileKindIcon";
import { lazyParts } from "../ui/lazyPartsFactory";
import { registerFeatureAdapters } from "../shared/state/featureAdapters";
import {
  registerWorkbenchSlots,
  type BrowserMenuPinSlotProps,
  type SourceBranchListSlotProps,
} from "../shared/state/workbenchSlots";
import { SpacesPart } from "./spacesPart";
import type * as BranchChunk from "./StatusBarDetails";

const BranchPart = lazyParts<typeof BranchChunk>(
  () => import("./StatusBarDetails"),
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
    preloadChatRowMenu: () => import("./ProjectChatActionPopover"),
    loadMermaidFigure: () => import("../features/chat/acp/MermaidFigure"),
  });
  registerFeatureAdapters({
    notify: () =>
      import("../features/files/workspaceNotifyCompose").then(
        (m) =>
          [
            m.WORKSPACE_NOTIFY_EVENT,
            m.workspaceNotifyBatchNotices,
            m.syncLiveProjectWorkspaceNotify,
            m.isIgnoreRuleFile,
          ] as const,
      ),
    diff: () => import("../features/diff/snapshotDiff"),
    chatEdit: () => import("../features/chat/acp/chatEditSummary"),
    admission: async () => {
      const [admission, summary] = await Promise.all([
        import("../app/agentDiffAdmission"),
        import("../features/chat/acp/chatEditSummary"),
      ]);
      admission.setAgentEditSummaryProjector(summary.projectAgentEditSummary);
      return admission;
    },
    rename: () => import("../features/files/fileRenameResult"),
    chatRuntime: () => import("../features/chat/AgentChatRuntime"),
    history: () => import("../features/chat/ImportedHistory"),
    transcript: () => import("../features/chat/TranscriptInteractions"),
    codeMirror: () => import("../features/files/CodeMirrorEditorRuntime"),
    textReplace: () => import("../features/files/editorTextReplace"),
    signIn: () => import("../features/harness/HarnessSignInStatus"),
    downloads: () => import("../features/browser/BrowserDownloadsPanel"),
    mermaid: () => import("../features/artifacts/mermaidEngine"),
    chatSearch: () => import("../features/chatSearch/ChatSearchControl"),
    fieldMic: () => import("../features/chat/voice/FieldDictationMic"),
  });
}
