import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as ImportChunk from "../ImportedHistory";

export const ImportPart = lazyParts<typeof ImportChunk>(
  () => import("../ImportedHistory"),
);
