import { selectAgentPaneView } from "../shared/state/agentPaneViews";
import { useAgentChangesState } from "../shared/state/agentChangesState";
import {
  type SubagentPaneShowInput,
  type SubagentPaneTarget,
  useSubagentPaneStore,
} from "./subagentPaneStore";

/** Opens or focuses a named subagent tab in the right pane cleanly. */
export function openSubagentTab(target: SubagentPaneShowInput): void {
  useAgentChangesState.getState().select(false);
  selectAgentPaneView(null);
  useSubagentPaneStore.getState().show(target);
}

/** Closes one named subagent tab in the right pane without closing siblings. */
export function closeSubagentTab(target: SubagentPaneTarget): void {
  useSubagentPaneStore.getState().closeTab(target);
}
