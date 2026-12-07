import { useEffect, useRef } from "react";
import { useWorkbenchStore } from "../app/store";
import { useSubagentPaneStore } from "../app/subagentPaneStore";
import { useAgentChangesState } from "../shared/state/agentChangesState";
import { launcherId, useAgentPaneViews } from "../shared/state/agentPaneViews";

/**
 * The focused Chat's views and its selected view or launcher. Choosing
 * Changes, Subagents, or a file, diff or browser tab since takes precedence.
 */
export function useAgentPaneViewsFor(
  chatId: string | null,
  expanded: boolean,
  onExpandedChange?: (expanded: boolean) => void,
) {
  const { views: all, selected: selectedId, tab, opened } = useAgentPaneViews();
  const otherTab = useWorkbenchStore(
    ({ activeTabId, tabs }) =>
      activeTabId !== tab &&
      tabs.some(({ id, kind }) => id === activeTabId && kind !== "chat"),
  );
  const changesSelected = useAgentChangesState((state) => state.selected);
  const subagentSelected = useSubagentPaneStore((state) => state.selected);
  const other = changesSelected || subagentSelected || otherTab;
  const views = all.filter((view) => view.chatId === chatId);
  const launcher =
    !other && chatId !== null && selectedId === launcherId(chatId);
  const selected =
    (!other && views.find((view) => view.id === selectedId)) || null;
  const seen = useRef(opened);
  useEffect(() => {
    if (opened > seen.current && !expanded && (selected || !selectedId))
      onExpandedChange?.(true);
    seen.current = opened;
  }, [expanded, onExpandedChange, opened, selected, selectedId]);
  return { views, selected, launcher };
}
