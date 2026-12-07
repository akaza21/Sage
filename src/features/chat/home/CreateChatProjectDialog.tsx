import {
  ChatProjectCreationSurface,
  type ChatProjectCreation,
} from "./ChatProjectCreationSurface";

export type { ChatProjectCreation };

export function CreateChatProjectDialog({
  creating,
  onClose,
}: {
  creating: ChatProjectCreation;
  onClose: () => void;
}) {
  return <ChatProjectCreationSurface creating={creating} onClose={onClose} />;
}
