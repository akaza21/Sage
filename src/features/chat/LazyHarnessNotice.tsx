import type { ComponentProps } from "react";
import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as HarnessNoticeChunk from "./HarnessDiscoveryNotice";

export const HarnessNoticePart = lazyParts<typeof HarnessNoticeChunk>(
  () => import("./HarnessDiscoveryNotice"),
);

export function LazyHarnessNotice(
  props: ComponentProps<typeof HarnessNoticeChunk.HarnessDiscoveryNotice>,
) {
  return <HarnessNoticePart part="HarnessDiscoveryNotice" {...props} />;
}
