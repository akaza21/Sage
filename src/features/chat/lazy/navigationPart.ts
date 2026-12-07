import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as ChatNavigationChunk from "../ChatNavigation";

export const NavigationPart = lazyParts<typeof ChatNavigationChunk>(
  () => import("../ChatNavigation"),
);
