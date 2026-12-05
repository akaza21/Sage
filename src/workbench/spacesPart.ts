import { lazyParts } from "../features/chat/lazyParts";
import type * as SpacesChunk from "./pinnedAppsLazy";

export const SpacesPart = lazyParts<typeof SpacesChunk>(
  () => import("./pinnedAppsLazy"),
);
