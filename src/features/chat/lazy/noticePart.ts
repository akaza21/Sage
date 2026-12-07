import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as SessionNoticeChunk from "../acp/SessionNoticeStrip";

export const NoticePart = lazyParts<typeof SessionNoticeChunk>(
  () => import("../acp/SessionNoticeStrip"),
);
