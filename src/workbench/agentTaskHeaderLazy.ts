import { lazyParts } from "../features/chat/lazyParts";
import type * as ResourcesChunk from "./AgentTaskResources";
import type * as SplitPickerChunk from "./AgentSplitChatPicker";

export const AgentTaskResourcesPart = lazyParts<typeof ResourcesChunk>(() =>
  import("./AgentTaskResources").then(async (module) => {
    await module.AgentTaskResources.preload();
    return module;
  }),
);

export const AgentSplitChatPickerPart = lazyParts<typeof SplitPickerChunk>(
  () => import("./AgentSplitChatPicker"),
);
