import { loadMermaidEngine } from "../features/artifacts";
import { loadBrowserElementChipsSlot } from "../features/browser";
import {
  loadAgentChatRuntime,
  loadChatEditSummary,
  loadFieldDictationMic,
  loadImportedHistory,
  loadMermaidFigure,
  loadOpenAgentInEditor,
  loadTranscriptInteractions,
} from "../features/chat";
import { loadChatSearchControl } from "../features/chatSearch";
import {
  loadAgentDiffAdmission,
  loadDiffHunks,
  loadSnapshotDiff,
} from "../features/diff";
import {
  FileKindIcon,
  loadCodeMirrorEditorRuntime,
  loadEditorTextReplace,
  loadSnapshotProjection,
} from "../features/files";
import { loadHarnessSignInStatus } from "../features/harness";
import { loadOutlineNavigation } from "../features/outline";
import { loadQuickOpenGateway } from "../features/quickOpen";
import { loadOpenEditorSettings } from "../features/settings";
import { lazyParts } from "../ui/lazyPartsFactory";
import { registerFeatureAdapters } from "../shared/state/featureAdapters";
import {
  registerWorkbenchSlots,
  type BrowserElementChipsSlotProps,
  type BrowserMenuPinSlotProps,
  type DiffHunksSlotProps,
  type SourceBranchListSlotProps,
  type WorkbenchSlots,
} from "../shared/state/workbenchSlots";
import type * as BranchChunk from "./chrome/StatusBarDetails";
import type * as SpacesChunk from "./navigation/pinnedAppsLazy";
import type { AttachedContext } from "../domain/attachedContext";

export const SpacesPart = lazyParts<typeof SpacesChunk>(
  () => import("./navigation/pinnedAppsLazy"),
);

const BranchPart = lazyParts<typeof BranchChunk>(
  () => import("./chrome/StatusBarDetails"),
);

const BrowserChipsPart = lazyParts(() =>
  loadBrowserElementChipsSlot().then(
    ({ BrowserElementChipsSlot, SentBrowserContext }) => ({
      BrowserElementChipsSlot,
      SentBrowserContext,
    }),
  ),
);

const DiffHunksPart = lazyParts(() =>
  loadDiffHunks().then(({ DiffHunks }) => ({ DiffHunks })),
);

function BrowserElementChipsLazySlot(props: BrowserElementChipsSlotProps) {
  return <BrowserChipsPart part="BrowserElementChipsSlot" {...props} />;
}

function SentBrowserContextLazySlot(props: {
  contexts: readonly AttachedContext[];
}) {
  return <BrowserChipsPart part="SentBrowserContext" {...props} />;
}

function DiffHunksLazySlot(props: DiffHunksSlotProps) {
  return <DiffHunksPart part="DiffHunks" {...props} />;
}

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
    loadMermaidFigure: () => loadMermaidFigure(),
    BrowserElementChipsSlot: BrowserElementChipsLazySlot,
    SentBrowserContext: SentBrowserContextLazySlot,
    DiffHunks: DiffHunksLazySlot,
    openPaneBrowser: (url, ownerChatId) =>
      void loadOpenAgentInEditor().then((m) =>
        m.openPaneBrowser(url, ownerChatId),
      ),
    findLocalSymbol: (path, content, selection) =>
      loadOutlineNavigation().then((m) =>
        m.findLocalSymbol(path, content, selection),
      ),
    loadChatSearchControl: (() =>
      loadChatSearchControl()) as WorkbenchSlots["loadChatSearchControl"],
    loadOpenEditorSettings: (() =>
      loadOpenEditorSettings()) as WorkbenchSlots["loadOpenEditorSettings"],
    queryQuickOpen: (request) =>
      loadQuickOpenGateway().then((m) => m.queryQuickOpen(request)),
  });
  registerFeatureAdapters({
    diff: () => loadSnapshotDiff(),
    chatEdit: () => loadChatEditSummary(),
    admission: async () => {
      const [admission, summary, snapshot] = await Promise.all([
        loadAgentDiffAdmission(),
        loadChatEditSummary(),
        loadSnapshotProjection(),
      ]);
      admission.setAgentEditSummaryProjector(summary.projectAgentEditSummary);
      return {
        snapshotProjectionRevision: snapshot.snapshotProjectionRevision,
        selectedSnapshotIsCurrent: admission.selectedSnapshotIsCurrent,
      };
    },
    chatRuntime: () => loadAgentChatRuntime(),
    history: () => loadImportedHistory(),
    transcript: () => loadTranscriptInteractions(),
    codeMirror: () => loadCodeMirrorEditorRuntime(),
    textReplace: () => loadEditorTextReplace(),
    signIn: () => loadHarnessSignInStatus(),
    mermaid: () => loadMermaidEngine(),
    fieldMic: () => loadFieldDictationMic(),
  });
}
