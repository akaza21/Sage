import { lazyParts } from "../ui/lazyPartsFactory";
import type * as NavigationChunk from "./AgentCollapsedNavigation";

export const AgentNavigationPart = lazyParts<typeof NavigationChunk>(
  () => import("./AgentCollapsedNavigation"),
);
