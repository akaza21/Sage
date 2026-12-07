import { useEffect, useState } from "react";

import { resourceHasGitMark } from "./gitMarks";
import type * as GitDecorationsUi from "./gitDecorationsUi";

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
    import("./gitDecorationsUi").then(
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
