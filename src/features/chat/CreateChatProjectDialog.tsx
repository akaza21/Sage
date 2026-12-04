import type { NewChatDraft } from "../../app/newChatDraftSlice";
import type { ProjectLayoutRequest } from "../../domain/workbench";
import { ChatProjectCreationSurface } from "./ChatProjectCreationSurface";
import type { ChatComposerDraft } from "../../domain/chatOwnership";

export interface ChatProjectCreation {
  layout: ProjectLayoutRequest | null;
  draft: NewChatDraft | null;
  text: string;
  composer?: ChatComposerDraft;
}

export function CreateChatProjectDialog({
  creating,
  onClose,
}: {
  creating: ChatProjectCreation;
  onClose: () => void;
}) {
  return <ChatProjectCreationSurface creating={creating} onClose={onClose} />;
}
