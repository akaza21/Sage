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
  snapshotProjectionRevision,
} from "../features/files";
import { loadHarnessSignInStatus } from "../features/harness";
import { parseSyntaxOutline } from "../features/outline";
import { loadQuickOpenGateway } from "../features/quickOpen";
import { loadOpenEditorSettings } from "../features/settings";
import { lazyParts } from "../ui/lazyPartsFactory";
import { registerFeatureAdapters } from "../shared/state/featureAdapters";
import {
  PIN_TO_SPACES_FALLBACK,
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

const BrowserChipsPart = lazyParts(loadBrowserElementChipsSlot);
const DiffHunksPart = lazyParts(() =>
  loadDiffHunks().then(({ DiffHunks }) => ({ DiffHunks })),
);

export function registerShellWorkbenchSlots(): void {
  registerWorkbenchSlots({
    FileKindIcon,
    SourceBranchList: (p: SourceBranchListSlotProps) => (
      <BranchPart part="SourceBranchList" {...p} />
    ),
    preloadBranchList: BranchPart.preload,
    BrowserMenuPinControl: (p: BrowserMenuPinSlotProps) => (
      <SpacesPart
        part="BrowserMenuPinItem"
        {...p}
        fallback={PIN_TO_SPACES_FALLBACK}
      />
    ),
    preloadChatRowMenu: () => import("./navigation/ProjectChatActionPopover"),
    loadMermaidFigure,
    BrowserElementChipsSlot: (p: BrowserElementChipsSlotProps) => (
      <BrowserChipsPart part="BrowserElementChipsSlot" {...p} />
    ),
    SentBrowserContext: (p: { contexts: readonly AttachedContext[] }) => (
      <BrowserChipsPart part="SentBrowserContext" {...p} />
    ),
    DiffHunks: (p: DiffHunksSlotProps) => (
      <DiffHunksPart part="DiffHunks" {...p} />
    ),
    openPaneBrowser: (url, ownerChatId) =>
      void loadOpenAgentInEditor().then((m) =>
        m.openPaneBrowser(url, ownerChatId),
      ),
    parseSyntaxOutline,
    loadChatSearchControl:
      loadChatSearchControl as WorkbenchSlots["loadChatSearchControl"],
    loadOpenEditorSettings:
      loadOpenEditorSettings as WorkbenchSlots["loadOpenEditorSettings"],
    queryQuickOpen: (request) =>
      loadQuickOpenGateway().then((m) => m.queryQuickOpen(request)),
  });
  registerFeatureAdapters({
    diff: loadSnapshotDiff,
    chatEdit: loadChatEditSummary,
    admission: async () => {
      const [admission, summary] = await Promise.all([
        loadAgentDiffAdmission(),
        loadChatEditSummary(),
      ]);
      admission.setAgentEditSummaryProjector(summary.projectAgentEditSummary);
      return {
        snapshotProjectionRevision,
        selectedSnapshotIsCurrent: admission.selectedSnapshotIsCurrent,
      };
    },
    chatRuntime: loadAgentChatRuntime,
    history: loadImportedHistory,
    transcript: loadTranscriptInteractions,
    codeMirror: loadCodeMirrorEditorRuntime,
    textReplace: loadEditorTextReplace,
    signIn: loadHarnessSignInStatus,
    mermaid: loadMermaidEngine,
    fieldMic: loadFieldDictationMic,
  });
}
