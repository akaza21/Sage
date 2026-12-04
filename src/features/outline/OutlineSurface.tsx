import { useWorkbenchStore } from "../../app/store";
import { resourceKey } from "../../domain/resourceIdentity";
import { outlineSummaryTitle } from "./outlineCard";
import { OutlineTree } from "./OutlineTree";
import { useSyntaxOutline } from "./useSyntaxOutline";

export function OutlineSurface() {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const transitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const isDiff = useWorkbenchStore(
    (s) => s.tabs.find((t) => t.id === s.activeTabId)?.kind === "diff",
  );
  const active = useSyntaxOutline();
  const outline = active?.status === "ready" ? active.outline : null;
  const symbols = outline?.symbols ?? [];
  const resource = active?.resource;

  return (
    <section className="outline-surface" aria-label="Outline">
      <header className="outline-surface__header">
        <h1>Outline</h1>
        <span>{outlineSummaryTitle(symbols.length, outline?.truncated)}</span>
      </header>
      {resource && symbols.length ? (
        <OutlineTree
          key={resourceKey(resource)}
          symbols={symbols}
          onOpen={(symbol) => {
            if (!projectId) return;
            void useWorkbenchStore.getState().openFileLocation({
              projectId,
              transitionEpoch,
              resource,
              lineNumber: symbol.line,
              columnNumber: symbol.column,
              selection: { kind: "caret" },
            });
          }}
          location={resource.relativePath}
        />
      ) : (
        <p className="outline-surface__empty" role="status">
          {EMPTY_MESSAGE[active?.status ?? ""] ??
            (isDiff ? "No outline for diff views." : "No file is open.")}
        </p>
      )}
    </section>
  );
}

const EMPTY_MESSAGE: Record<string, string> = {
  reading: "Reading symbols…",
  unsupported: "No outline for this file type.",
  "too-large": "This file is too large for an outline.",
  ready: "No symbols for the active file.",
};
