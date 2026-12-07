import { createContext, type ComponentType, type ReactNode } from "react";
import type { AcpItem } from "../../domain/acp";
import type { RootRepositoryStatus } from "../../domain/workbench";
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
