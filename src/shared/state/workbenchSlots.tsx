import type { ComponentType, ReactNode } from "react";
import type { AcpItem } from "../../domain/acp";
import type { RootRepositoryStatus } from "../../domain/workbench";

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

export type WorkbenchSlots = {
  PlanSummaryChip: ComponentType<{ item: PlanItem }>;
  NewChatButton: ComponentType;
  SourceBranchList: ComponentType<SourceBranchListSlotProps>;
  preloadBranchList: () => Promise<unknown>;
  BrowserMenuPinControl: ComponentType<BrowserMenuPinSlotProps>;
  preloadChatRowMenu: () => Promise<unknown>;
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
