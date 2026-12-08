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
import type { OutlineNavigationTree } from "../../domain/outlineNavigation";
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

type QuickOpenSlotRequest = {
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

type QuickOpenSlotResponse = {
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
  parseSyntaxOutline: (
    path: string,
    content: string,
  ) => Promise<OutlineNavigationTree | null>;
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

const renderSlot =
  <P extends object>(key: keyof WorkbenchSlots, fallback?: ReactNode) =>
  (props: P) => {
    const Component = registeredSlots[key] as ComponentType<P> | undefined;
    return Component ? (
      <Component {...props} />
    ) : fallback !== undefined ? (
      fallback
    ) : (
      ((props as { fallback?: ReactNode }).fallback ?? null)
    );
  };

export const WorkbenchPlanSummaryChip = /*#__PURE__*/ renderSlot<{
  item: PlanItem;
}>("PlanSummaryChip");
export const WorkbenchNewChatButton =
  /*#__PURE__*/ renderSlot<Record<string, never>>("NewChatButton");
export const WorkbenchFileKindIcon =
  /*#__PURE__*/ renderSlot<FileKindIconSlotProps>("FileKindIcon");
export const WorkbenchBrowserElementChips =
  /*#__PURE__*/ renderSlot<BrowserElementChipsSlotProps>(
    "BrowserElementChipsSlot",
  );
export const WorkbenchSentBrowserContext = /*#__PURE__*/ renderSlot<{
  contexts: readonly AttachedContext[];
}>("SentBrowserContext");
export const WorkbenchDiffHunks =
  /*#__PURE__*/ renderSlot<DiffHunksSlotProps>("DiffHunks");
export const WorkbenchSourceBranchList =
  /*#__PURE__*/ renderSlot<SourceBranchListSlotProps>("SourceBranchList");

export const PIN_TO_SPACES_FALLBACK = (
  <button role="menuitem" type="button" disabled>
    Pin to Spaces
  </button>
);

export const WorkbenchBrowserMenuPinControl =
  /*#__PURE__*/ renderSlot<BrowserMenuPinSlotProps>(
    "BrowserMenuPinControl",
    PIN_TO_SPACES_FALLBACK,
  );

export function WorkbenchMermaidFigure(props: MermaidFigureSlotProps) {
  const load = registeredSlots.loadMermaidFigure;
  return load ? (
    <LazyModuleBoundary
      label="Diagram renderer"
      load={load}
      render={(MermaidFigure) => <MermaidFigure {...props} />}
    />
  ) : null;
}

const callSlot = <K extends keyof WorkbenchSlots>(
  key: K,
  fallback?: () => unknown,
): WorkbenchSlots[K] =>
  ((...args: unknown[]) =>
    (registeredSlots[key] as ((...a: unknown[]) => unknown) | undefined)?.(
      ...args,
    ) ?? fallback?.()) as WorkbenchSlots[K];

const resolveVoid = () => Promise.resolve();
const missingSlot = (key: string) => () =>
  Promise.reject(new Error(`${key} not registered.`));

export const preloadWorkbenchBranchList = /*#__PURE__*/ callSlot(
  "preloadBranchList",
  resolveVoid,
);
export const preloadWorkbenchChatRowMenu = /*#__PURE__*/ callSlot(
  "preloadChatRowMenu",
  resolveVoid,
);
export const openWorkbenchPaneBrowser =
  /*#__PURE__*/ callSlot("openPaneBrowser");
export const parseWorkbenchSyntaxOutline = /*#__PURE__*/ callSlot(
  "parseSyntaxOutline",
  () => Promise.resolve(null),
);
export const loadWorkbenchChatSearchControl = /*#__PURE__*/ callSlot(
  "loadChatSearchControl",
  missingSlot("loadChatSearchControl"),
);
export const loadWorkbenchOpenEditorSettings = /*#__PURE__*/ callSlot(
  "loadOpenEditorSettings",
  missingSlot("loadOpenEditorSettings"),
);
export const queryWorkbenchQuickOpen = /*#__PURE__*/ callSlot(
  "queryQuickOpen",
  missingSlot("queryQuickOpen"),
);

const MAX_RECENT_FILES = 50;
let recentProjectId: string | null = null;
let recentFileEntries: ResourceRef[] = [];

export const readWorkbenchRecentFiles = (
  projectId: string,
): readonly ResourceRef[] =>
  projectId === recentProjectId ? recentFileEntries : [];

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
  return (lastQuickOpenStamp = Math.max(now * 1000, lastQuickOpenStamp + 1));
}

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
  )
    return false;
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

export const editorNavigationUpdate = () =>
  window.matchMedia?.(COMPACT_WORKBENCH_QUERY).matches
    ? { sidebarOpen: false }
    : undefined;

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
