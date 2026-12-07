import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as ComposerOptionsChunk from "../composer/ComposerAddActions";

export const ComposerOptionsPart = lazyParts<
  Pick<
    typeof ComposerOptionsChunk,
    | "ComposerOptionsMenu"
    | "ListedHarnessModels"
    | "ComposerNoticeSurface"
    | "HarnessAccountMenu"
  >
>(() => import("../composer/ComposerAddActions"));
