import { lazyParts } from "../ui/lazyPartsFactory";
import type * as SpacesChunk from "./pinnedAppsLazy";

export const SpacesPart = lazyParts<typeof SpacesChunk>(
  () => import("./pinnedAppsLazy"),
);
