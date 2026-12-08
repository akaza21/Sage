import { useEffect } from "react";

import {
  readWorkbenchNavigationSnapshot,
  subscribeWorkbenchStore,
} from "../../app/workbenchReads";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { whenIdle } from "../../ui/useRetainedElement";

import {
  closeQuickOpen,
  noteRecentFile,
  useQuickOpenStore,
} from "./quickOpenState";

import type { WorkbenchWindowMode } from "../../shared/state/workbenchWindowMode";

const loadQuickOpen = () => import("./QuickOpen");
/** Idle preloading avoids a cold import when Quick Open opens later. */
const preloadWhenIdle = () =>
  whenIdle(() => void loadQuickOpen().catch(() => undefined));

export function QuickOpenHost({
  windowMode = "editor",
}: {
  windowMode?: WorkbenchWindowMode;
}) {
  const open = useQuickOpenStore((state) => state.open);
  const opening = useQuickOpenStore((state) => state.opening);
  const seed = useQuickOpenStore((state) => state.seed);
  useEffect(preloadWhenIdle, []);
  useEffect(() => {
    let lastTabId: string | null | undefined;
    const note = () => {
      const { project, tabs, activeTabId } = readWorkbenchNavigationSnapshot();
      if (activeTabId === lastTabId) return;
      lastTabId = activeTabId;
      const tab = tabs.find((item) => item.id === activeTabId);
      if (project && tab?.kind === "file" && tab.resource) {
        noteRecentFile(project.id, tab.resource);
      }
    };
    note();
    return subscribeWorkbenchStore(note);
  }, []);
  if (!open) return null;
  return (
    <LazyModuleBoundary
      label="Quick Open"
      load={loadQuickOpen}
      fallback={null}
      render={(QuickOpen) => (
        <QuickOpen
          key={opening}
          seed={seed}
          windowMode={windowMode}
          onClose={closeQuickOpen}
        />
      )}
    />
  );
}

export default QuickOpenHost;
