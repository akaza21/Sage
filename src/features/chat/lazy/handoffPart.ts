import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as HandoffChunk from "../ChatHandoffDialog";

export const HandoffPart = lazyParts<typeof HandoffChunk>(
  () => import("../ChatHandoffDialog"),
);
