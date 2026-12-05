import { lazyParts } from "../ui/lazyPartsFactory";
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
    SourceBranchList: SourceBranchListSlot,
    preloadBranchList: () => BranchPart.preload(),
    BrowserMenuPinControl: BrowserMenuPinControlSlot,
    preloadChatRowMenu: () => import("./ProjectChatActionPopover"),
  });
}
