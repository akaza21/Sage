import {
  dispatchSetChatProject,
  setChatProjectCreationState,
} from "../state/lazySelectors";
import {
  dispatchActivateTab,
  dispatchCaptureChatOwnership,
  dispatchSwitchProject,
  readWorkbenchNavigationSnapshot as readChatWorkbenchSnapshot,
} from "../../../app/workbenchReads";
import {
  dispatchRestoreChatComposer,
  dispatchSetChatHarnessSelection,
} from "../state/chatActionSelectors";
import { CreateProjectDialog } from "./CreateProjectDialog";
import type { NewChatDraft } from "../state/newChatDraftSlice";
import type { ProjectLayoutRequest } from "../../../domain/chat";
import type { ChatComposerDraft } from "../../../domain/chatOwnership";

export interface ChatProjectCreation {
  layout: ProjectLayoutRequest | null;
  draft: NewChatDraft | null;
  text: string;
  composer?: ChatComposerDraft;
}

export function ChatProjectCreationSurface({
  creating,
  onClose,
}: {
  creating: ChatProjectCreation;
  onClose: () => void;
}) {
  const owned =
    creating.draft?.submission.status === "created"
      ? creating.draft.submission.chatId
      : creating.draft
        ? null
        : creating.layout?.activeTabId;
  return (
    <CreateProjectDialog
      onClose={onClose}
      sourceChatId={owned ?? undefined}
      onCreated={async () => {
        let state = readChatWorkbenchSnapshot();
        const target = state.project?.id;
        if (!target) return;
        if (owned && creating.layout) {
          await dispatchSetChatProject(
            target,
            {
              ...creating.layout,
              activeTabId: owned,
            },
            {
              ...creating.composer,
              composerText: creating.text,
              attachedContext: creating.composer?.attachedContext ?? [],
            },
          );
          state = readChatWorkbenchSnapshot();
          if (state.activeTabId !== owned || state.project?.id !== target) {
            // An unknown or committed recovery failure must remain blocked.
            if (state.phase === "error") return false;
            const error = state.error;
            await dispatchSwitchProject(creating.layout.projectId);
            await dispatchActivateTab(owned);
            const owner = dispatchCaptureChatOwnership(owned);
            if (owner) {
              dispatchRestoreChatComposer(
                owner,
                creating.text,
                creating.composer?.attachedContext ?? [],
              );
              if (creating.composer)
                dispatchSetChatHarnessSelection(owner, {
                  harnessId: creating.composer.harnessId ?? null,
                  modelId: creating.composer.modelId ?? null,
                });
            }
            setChatProjectCreationState({
              error,
              ...(creating.draft
                ? { agentCenter: "draft", newChatDraft: creating.draft }
                : {}),
            });
            return false;
          }
        }
        if (creating.draft) {
          setChatProjectCreationState({
            agentCenter: "draft",
            newChatDraft: {
              ...creating.draft,
              projectId: target,
              targetProjectId: target,
              submission: { status: "created", chatId: state.activeTabId! },
            },
          });
        }
      }}
    />
  );
}
