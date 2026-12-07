export {
  ForkDivider,
  InheritedHistory,
  ImportedHistoryView,
} from "./ForkHistory";
export {
  BackgroundProcesses,
  SessionSurfacePanel,
} from "../acp/controls/SessionSurfacePanel";
export { AnswerMoreActions } from "./ForkChat";

import type { ComponentProps } from "react";
import { ForkChatDialog } from "./ForkChat";
import { RewindChatDialog } from "./RewindChatDialog";
import type { ConversationRequest } from "../home/newProjectChat";

export function ConversationDialog({
  request,
  ...props
}: {
  request: ConversationRequest;
} & Pick<ComponentProps<typeof ForkChatDialog>, "focusRoot" | "onClose">) {
  return "kind" in request ? (
    <RewindChatDialog {...request} {...props} />
  ) : (
    <ForkChatDialog {...request} {...props} />
  );
}
