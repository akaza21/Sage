import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as EditSummaryChunk from "../acp/turns/TurnEditSummary";

export const EditSummaryPart = lazyParts<typeof EditSummaryChunk>(
  () => import("../acp/turns/TurnEditSummary"),
);
