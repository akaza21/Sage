import {
  createContext,
  type ComponentType,
  type ReactNode,
  type RefObject,
} from "react";
import { create } from "zustand";
import type { AcpItem } from "../../domain/acp";
import type { AttachedContext } from "../../domain/attachedContext";
import type { FileDiff } from "../../domain/editor";
import type { RootRepositoryStatus } from "../../domain/repository";
import type { ResourceRef } from "../../domain/resource";
import { sameResource } from "../../domain/resourceIdentity";
import type { SettingsPageId } from "../../domain/settingsNavigation";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";

export type MermaidFigureSlotProps = {
  source: string;
  copySource?: boolean;
  card?: boolean;
};

export type PlanItem = Extract<AcpItem, { kind: "plan" }>;

export type SourceBranchListSlotProps = {
  repository: RootRepositoryStatus;
  rootLabel: string;
  disabled: boolean;
  triggerLabel: ReactNode;
  triggerRole?: "menuitem";
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  manageBranches?: boolean;
  triggerClassName?: string;
  stateTitle?: string;
  fallback?: ReactNode;
  onLoadFailed?: () => void;
};

export type BrowserMenuPinSlotProps = {
  tab: { id: string; title: string; browserUrl?: string };
  page: { url: string } | null;
  navigation: { title?: string | null } | null;
  menuOpen: boolean;
  onRun: (action?: () => void) => void;
};

export type FileKindIconSlotProps = {
  path: string;
  entryKind?: "file" | "directory" | "symlink";
  size?: number;
};

/** True in the Editor window: an open File's tab closes for a rename and
 * reopens at the new name. Elsewhere an open File must be closed first. */
export const ExplorerReleasesOpenFiles = createContext(false);

export type BrowserElementChipsSlotProps = {
  contexts: readonly AttachedContext[];
  disabled?: boolean;
  onRemove?: (context: AttachedContext) => void;
};

export type DiffHunksSlotProps = {
  diff: FileDiff;
  label: string;
  maxLines?: number;
  limitMessage?: string;
};

export type QuickOpenSlotRequest = {
  projectId: string;
  expectedTransitionEpoch: number;
  query: string;
  limit: number;
  generation: number;
  session: number;
  recent: readonly ResourceRef[];
  browse?: boolean;
};

export type QuickOpenSlotMatch = ResourceRef & { positions: number[] };

export type QuickOpenSlotResponse = {
  state: "ready" | "superseded";
  results: QuickOpenSlotMatch[];
  indexedFiles: number;
  truncated: boolean;
  refreshing: boolean;
};

export type WorkbenchSlots = {
  PlanSummaryChip: ComponentType<{ item: PlanItem }>;
  NewChatButton: ComponentType;
  FileKindIcon: ComponentType<FileKindIconSlotProps>;
  SourceBranchList: ComponentType<SourceBranchListSlotProps>;
  preloadBranchList: () => Promise<unknown>;
  BrowserMenuPinControl: ComponentType<BrowserMenuPinSlotProps>;
  preloadChatRowMenu: () => Promise<unknown>;
  loadMermaidFigure: () => Promise<{
    default: ComponentType<MermaidFigureSlotProps>;
  }>;
  BrowserElementChipsSlot: ComponentType<BrowserElementChipsSlotProps>;
  SentBrowserContext: ComponentType<{ contexts: readonly AttachedContext[] }>;
  DiffHunks: ComponentType<DiffHunksSlotProps>;
  openPaneBrowser: (url?: string, ownerChatId?: string | null) => void;
  findLocalSymbol: (
    path: string,
    content: string,
    selection: { start: number; end: number },
  ) => Promise<{ start: number; end: number } | null>;
  loadChatSearchControl: () => Promise<{
    ChatSearchControl: ComponentType<{
      showTrigger?: boolean;
      triggerRef?: RefObject<HTMLButtonElement | null>;
    }>;
  }>;
  loadOpenEditorSettings: () => Promise<{
    default: (...args: never[]) => Promise<void>;
  }>;
  queryQuickOpen: (
    request: QuickOpenSlotRequest,
  ) => Promise<QuickOpenSlotResponse>;
};

let registeredSlots: Partial<WorkbenchSlots> = {};

export function registerWorkbenchSlots(slots: Partial<WorkbenchSlots>): void {
  registeredSlots = { ...registeredSlots, ...slots };
}

export function resetWorkbenchSlotsForTest(): void {
  registeredSlots = {};
}

export function WorkbenchPlanSummaryChip({ item }: { item: PlanItem }) {
  const Component = registeredSlots.PlanSummaryChip;
  return Component ? <Component item={item} /> : null;
}

export function WorkbenchNewChatButton() {
  const Component = registeredSlots.NewChatButton;
  return Component ? <Component /> : null;
}

export function WorkbenchFileKindIcon(props: FileKindIconSlotProps) {
  const Component = registeredSlots.FileKindIcon;
  return Component ? <Component {...props} /> : null;
}

export function WorkbenchSourceBranchList(props: SourceBranchListSlotProps) {
  const Component = registeredSlots.SourceBranchList;
  return Component ? <Component {...props} /> : (props.fallback ?? null);
}

export function preloadWorkbenchBranchList(): Promise<unknown> {
  return registeredSlots.preloadBranchList
    ? registeredSlots.preloadBranchList()
    : Promise.resolve();
}

export function WorkbenchBrowserMenuPinControl(props: BrowserMenuPinSlotProps) {
  const Component = registeredSlots.BrowserMenuPinControl;
  return Component ? (
    <Component {...props} />
  ) : (
    <button role="menuitem" type="button" disabled>
      Pin to Spaces
    </button>
  );
}

export function preloadWorkbenchChatRowMenu(): Promise<unknown> {
  return registeredSlots.preloadChatRowMenu
    ? registeredSlots.preloadChatRowMenu()
    : Promise.resolve();
}

export function WorkbenchMermaidFigure(props: MermaidFigureSlotProps) {
  const load = registeredSlots.loadMermaidFigure;
  if (!load) return null;
  return (
    <LazyModuleBoundary
      label="Diagram renderer"
      load={load}
      render={(MermaidFigure) => <MermaidFigure {...props} />}
    />
  );
}

export function WorkbenchBrowserElementChips(
  props: BrowserElementChipsSlotProps,
) {
  const Component = registeredSlots.BrowserElementChipsSlot;
  return Component ? <Component {...props} /> : null;
}

export function WorkbenchSentBrowserContext(props: {
  contexts: readonly AttachedContext[];
}) {
  const Component = registeredSlots.SentBrowserContext;
  return Component ? <Component {...props} /> : null;
}

export function WorkbenchDiffHunks(props: DiffHunksSlotProps) {
  const Component = registeredSlots.DiffHunks;
  return Component ? <Component {...props} /> : null;
}

export function openWorkbenchPaneBrowser(
  url?: string,
  ownerChatId?: string | null,
): void {
  registeredSlots.openPaneBrowser?.(url, ownerChatId);
}

export function findWorkbenchLocalSymbol(
  path: string,
  content: string,
  selection: { start: number; end: number },
): Promise<{ start: number; end: number } | null> {
  return registeredSlots.findLocalSymbol
    ? registeredSlots.findLocalSymbol(path, content, selection)
    : Promise.resolve(null);
}

export function loadWorkbenchChatSearchControl(): Promise<{
  ChatSearchControl: ComponentType<{
    showTrigger?: boolean;
    triggerRef?: RefObject<HTMLButtonElement | null>;
  }>;
}> {
  if (!registeredSlots.loadChatSearchControl) {
    return Promise.reject(new Error("Chat search control not registered."));
  }
  return registeredSlots.loadChatSearchControl();
}

export function loadWorkbenchOpenEditorSettings(): Promise<{
  default: (...args: never[]) => Promise<void>;
}> {
  if (!registeredSlots.loadOpenEditorSettings) {
    return Promise.reject(new Error("Editor settings loader not registered."));
  }
  return registeredSlots.loadOpenEditorSettings();
}

export function queryWorkbenchQuickOpen(
  request: QuickOpenSlotRequest,
): Promise<QuickOpenSlotResponse> {
  if (!registeredSlots.queryQuickOpen) {
    return Promise.reject(new Error("Quick open query not registered."));
  }
  return registeredSlots.queryQuickOpen(request);
}

const MAX_RECENT_FILES = 50;
let recentProjectId: string | null = null;
let recentFileEntries: ResourceRef[] = [];

export function readWorkbenchRecentFiles(
  projectId: string,
): readonly ResourceRef[] {
  return projectId === recentProjectId ? recentFileEntries : [];
}

export function noteWorkbenchRecentFile(
  projectId: string,
  resource: ResourceRef,
): void {
  if (projectId !== recentProjectId) {
    recentProjectId = projectId;
    recentFileEntries = [];
  }
  recentFileEntries = [
    resource,
    ...recentFileEntries.filter(
      (item) =>
        item.rootId !== resource.rootId ||
        item.relativePath !== resource.relativePath,
    ),
  ].slice(0, MAX_RECENT_FILES);
}

let lastQuickOpenStamp = 0;

export function nextWorkbenchQuickOpenStamp(now = Date.now()): number {
  lastQuickOpenStamp = Math.max(now * 1000, lastQuickOpenStamp + 1);
  return lastQuickOpenStamp;
}

// A request no editor takes soon (the File failed to open) expires, so it
// cannot steal focus later.
const EDITOR_FOCUS_LIFETIME_MS = 5_000;
let editorFocusRequest: { resource: ResourceRef; at: number } | null = null;
const editorFocusListeners = new Set<() => void>();

export function requestEditorFocus(resource: ResourceRef): void {
  editorFocusRequest = { resource, at: Date.now() };
  for (const listener of editorFocusListeners) listener();
}

export function takeEditorFocusRequest(resource: ResourceRef): boolean {
  if (
    !editorFocusRequest ||
    !sameResource(editorFocusRequest.resource, resource)
  ) {
    return false;
  }
  const taken = Date.now() - editorFocusRequest.at < EDITOR_FOCUS_LIFETIME_MS;
  editorFocusRequest = null;
  return taken;
}

export function subscribeEditorFocusRequest(listener: () => void) {
  editorFocusListeners.add(listener);
  return () => {
    editorFocusListeners.delete(listener);
  };
}

export const COMPACT_WORKBENCH_QUERY = "(max-width: 760px)";

function isCompactWorkbenchViewport() {
  return Boolean(window.matchMedia?.(COMPACT_WORKBENCH_QUERY).matches);
}

export function editorNavigationUpdate() {
  return isCompactWorkbenchViewport() ? { sidebarOpen: false } : undefined;
}

export const useProjectCreationState = create(() => ({ open: false }));

export const openProjectCreation = () =>
  useProjectCreationState.setState({ open: true });

export const closeProjectCreation = () =>
  useProjectCreationState.setState({ open: false });

export const useSettingsPageRequest = create<{
  page: SettingsPageId | null;
  focusSearch: boolean;
}>(() => ({ page: null, focusSearch: false }));

export function requestSettingsPage(
  page?: SettingsPageId,
  options?: { focusSearch?: boolean },
): void {
  const focus = !!options?.focusSearch;
  if (page || focus)
    useSettingsPageRequest.setState((p) => ({
      page: page ?? p.page,
      focusSearch: focus || p.focusSearch,
    }));
}
