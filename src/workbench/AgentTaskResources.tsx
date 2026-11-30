import type { ComponentProps } from "react";
import type { AgentResourcesPopover as ResourcesPopover } from "./AgentResourcesPopover";
import { lazyParts } from "../features/chat/lazyParts";
import type * as ResourcesChunk from "./AgentResourcesPopover";

const ResourcesPart = lazyParts<typeof ResourcesChunk>(
  () => import("./AgentResourcesPopover"),
);

export function AgentTaskResources(
  props: ComponentProps<typeof ResourcesPopover>,
) {
  return <ResourcesPart {...props} part="AgentResourcesPopover" />;
}

AgentTaskResources.preload = ResourcesPart.preload;
