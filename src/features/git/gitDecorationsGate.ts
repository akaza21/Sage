import { markedGitState } from "../../domain/gitMutation";
import type { ProjectRepositoryStatus } from "../../domain/repository";
import type { ResourceRef } from "../../domain/workbench";
import { useEditorSettingsStore } from "../../app/editor/editorSettingsStore";
import { useWorkbenchStore } from "../../app/store";
import type { RootGitDecorations } from "./gitDecorations";
import { useEffect, useState } from "react";
import type * as GitDecorationsUi from "./GitDecorationsView";

export { resourceHasGitMark };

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
  const root = useWorkbenchStore((state) =>
    enabled
      ? state.repositories.roots.find(
          (item) => item.rootId === rootId && item.state === "repository",
        )
      : undefined,
  );
  const ui = useGitDecorationsUi(root !== undefined);
  return root && ui ? { decorations: ui.rootGitDecorations(root), ui } : null;
}

function resourceHasGitMark(
  repositories: ProjectRepositoryStatus,
  resource: ResourceRef,
): boolean {
  return (
    repositories.roots
      .find(
        (root) =>
          root.rootId === resource.rootId && root.state === "repository",
      )
      ?.changes.some(
        (change) =>
          change.resource.relativePath === resource.relativePath &&
          markedGitState(change) !== null,
      ) ?? false
  );
}
