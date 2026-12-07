import { useOutlineWorkbench } from "./state/selectors";
import { resourceKey } from "../../domain/resourceIdentity";
import { outlineSummaryTitle } from "./OutlineTree";
import { OutlineTree } from "./OutlineTree";
import { useSyntaxOutline } from "./useSyntaxOutline";
import {
  useNativeTransitionEpoch,
  useOpenProjectId,
} from "../../app/workbenchReads";

export function OutlineSurface() {
  const projectId = useOpenProjectId();
  const transitionEpoch = useNativeTransitionEpoch();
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
            void useOutlineWorkbench.getState().openFileLocation({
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
          {EMPTY_MESSAGE[active?.status ?? ""] ?? "No file is open."}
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
