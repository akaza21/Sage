import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as ChatNavigationChunk from "../transcript/ChatNavigation";

export const NavigationPart = lazyParts<typeof ChatNavigationChunk>(
  () => import("../transcript/ChatNavigation"),
);
