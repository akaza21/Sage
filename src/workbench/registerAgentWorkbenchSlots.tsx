import { lazyParts } from "../features/chat/lazyParts";
import {
  registerWorkbenchSlots,
  type BrowserMenuPinSlotProps,
  type PlanItem,
  type SourceBranchListSlotProps,
} from "../shared/state/workbenchSlots";
import { AgentNavigationPart } from "./agentNavigationLazy";
import { AgentTaskResourcesPart } from "./agentTaskHeaderLazy";
import { SpacesPart } from "./spacesPart";
import type * as BranchChunk from "./StatusBarDetails";

const BranchPart = lazyParts<typeof BranchChunk>(
  () => import("./StatusBarDetails"),
);

function PlanSummaryChipSlot({ item }: { item: PlanItem }) {
  return <AgentTaskResourcesPart part="PlanSummaryChip" item={item} />;
}

function NewChatButtonSlot() {
  return <AgentNavigationPart part="AgentNewChatButton" />;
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

let initialized = false;

export function registerAgentWorkbenchSlots(): void {
  if (initialized) return;
  initialized = true;
  registerWorkbenchSlots({
    PlanSummaryChip: PlanSummaryChipSlot,
    NewChatButton: NewChatButtonSlot,
    SourceBranchList: SourceBranchListSlot,
    preloadBranchList: () => BranchPart.preload(),
    BrowserMenuPinControl: BrowserMenuPinControlSlot,
    preloadChatRowMenu: () => import("./ProjectChatActionPopover"),
  });
}
