import {
  registerWorkbenchSlots,
  type PlanItem,
} from "../shared/state/workbenchSlots";
import { AgentNavigationPart } from "./agentNavigationLazy";
import { AgentTaskResourcesPart } from "./agentTaskHeaderLazy";

function PlanSummaryChipSlot({ item }: { item: PlanItem }) {
  return <AgentTaskResourcesPart part="PlanSummaryChip" item={item} />;
}

function NewChatButtonSlot() {
  return <AgentNavigationPart part="AgentNewChatButton" />;
}

export function registerAgentWorkbenchSlots(): void {
  registerWorkbenchSlots({
    PlanSummaryChip: PlanSummaryChipSlot,
    NewChatButton: NewChatButtonSlot,
  });
}
