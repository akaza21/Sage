import { useEditorSettingsStore } from "../../shared/state/editorSettingsStore";
import { useRepositoryRoot } from "./state/selectors";
import type { RootGitDecorations } from "./gitDecorations";
import { useEffect, useState } from "react";
import type * as GitDecorationsUi from "./GitDecorationsView";

export type GitDecorationsUiModule = typeof GitDecorationsUi;

let loaded: GitDecorationsUiModule | undefined;

export function useGitDecorationsUi(
  wanted: boolean,
): GitDecorationsUiModule | undefined {
  const [module, setModule] = useState(loaded);
  // A load that finished while not wanted is ready the moment it is again.
  const ready = module ?? loaded;
  useEffect(() => {
    if (!wanted || ready) return;
    let live = true;
    import("./GitDecorationsView").then(
      (next) => {
        loaded = next;
        if (live) setModule(next);
      },
      (error: unknown) => console.warn("Git decorations could not load", error),
    );
    return () => {
      live = false;
    };
  }, [ready, wanted]);
  return wanted ? ready : undefined;
}

interface RootGitDecorationsView {
  decorations: RootGitDecorations;
  ui: GitDecorationsUiModule;
}

/** Null while `git.decorations` is off, outside a repository, or until the chunk loads. */
export function useRootGitDecorations(
  rootId: string,
): RootGitDecorationsView | null {
  const enabled = useEditorSettingsStore(
    (store) => store.settings["git.decorations"],
  );
  const root = useRepositoryRoot(rootId, enabled);
  const ui = useGitDecorationsUi(root !== undefined);
  return root && ui ? { decorations: ui.rootGitDecorations(root), ui } : null;
}
