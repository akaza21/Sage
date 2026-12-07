import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as NavigationChunk from "../navigation/AgentCollapsedNavigation";
import type * as ResourcesChunk from "./AgentTaskResources";

export const AgentTaskResourcesPart = lazyParts<typeof ResourcesChunk>(() =>
  import("./AgentTaskResources").then(async (module) => {
    await module.AgentTaskResources.preload();
    return module;
  }),
);

export const AgentNavigationPart = lazyParts<typeof NavigationChunk>(
  () => import("../navigation/AgentCollapsedNavigation"),
);
