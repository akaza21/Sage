import type { ComponentProps } from "react";
import { lazyParts } from "../../../ui/lazyPartsFactory";
import { ArrowRightLeft } from "../../../ui/leanIcons";
import type * as HandoffControlChunk from "../conversation/ChatHandoffControl";

const HandoffControlPart = lazyParts<typeof HandoffControlChunk>(
  () => import("../conversation/ChatHandoffControl"),
);
export const preloadChatHandoffControl = HandoffControlPart.preload;
// Until it loads, an invisible copy holds its place so the controls beside it
// never shift.
export function ChatHandoffControl(
  props: ComponentProps<typeof HandoffControlChunk.ChatHandoffControl>,
) {
  return (
    <HandoffControlPart
      part="ChatHandoffControl"
      {...props}
      fallback={
        <div className="handoff-control" style={{ visibility: "hidden" }}>
          <button
            className={props.menuItem ? "menu-item" : "button button--compact"}
            type="button"
            disabled
            tabIndex={-1}
            aria-hidden="true"
          >
            <ArrowRightLeft size={14} aria-hidden="true" />
            Hand off
          </button>
        </div>
      }
    />
  );
}
