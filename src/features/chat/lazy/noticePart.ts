import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as SessionNoticeChunk from "../acp/controls/SessionNoticeStrip";

export const NoticePart = lazyParts<typeof SessionNoticeChunk>(
  () => import("../acp/controls/SessionNoticeStrip"),
);
