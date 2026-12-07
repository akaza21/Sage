import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as EditSummaryChunk from "../acp/TurnEditSummary";

export const EditSummaryPart = lazyParts<typeof EditSummaryChunk>(
  () => import("../acp/TurnEditSummary"),
);
