import { useEffect } from "react";

import { subscribeRecentQuickOpenFiles } from "./state/selectors";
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
  useEffect(() => subscribeRecentQuickOpenFiles(noteRecentFile), []);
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
