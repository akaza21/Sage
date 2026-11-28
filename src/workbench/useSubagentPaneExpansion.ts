import { useEffect, useRef } from "react";
import { selectAgentPaneView } from "./agentPaneViews";
import { useAgentChangesState } from "./agentChangesState";

export function useSubagentPaneExpansion({
  expanded,
  selected,
  openSeq,
  onExpandedChange,
}: {
  expanded: boolean;
  selected: boolean;
  openSeq: number;
  onExpandedChange?: (expanded: boolean) => void;
}) {
  const previousSeq = useRef(openSeq);
  useEffect(() => {
    const previous = previousSeq.current;
    previousSeq.current = openSeq;
    if (openSeq <= 0 || previous === openSeq) return;
    useAgentChangesState.getState().select(false);
    selectAgentPaneView(null);
    if (selected && !expanded) {
      onExpandedChange?.(true);
    }
  }, [expanded, onExpandedChange, openSeq, selected]);
}
