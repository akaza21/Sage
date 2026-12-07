import type { ReactNode } from "react";
import {
  useChatUi,
  useChatWorkbench,
  useChatHarnesses,
} from "../state/selectors";
import type { ComposerStatusNoticeProps } from "../composer/chatComposerRegionProps";
import { ComposerStatusMessages } from "../composer/ComposerStatusMessages";
import { HarnessSignInPart } from "../lazyParts";
import { clearChatSignInError } from "./chatSignInRecovery";
import { useNativeTransitionEpoch } from "../../../app/workbenchReads";

export function HarnessAccountMenu(props: {
  avatar: ReactNode;
  onShowHarnesses?: () => void;
}) {
  return <HarnessSignInPart part="HarnessAccountMenu" {...props} />;
}

export function ComposerNoticeSurface({
  chatAuth,
  ...notices
}: ComposerStatusNoticeProps) {
  return chatAuth ? (
    <ChatSignInNotices {...notices} {...chatAuth} />
  ) : (
    <ComposerStatusMessages {...notices} />
  );
}

/** Command refusals have no turn yet; turn failures own their inline recovery. */
function ChatSignInNotices({
  page,
  errorKind,
  boundChatId,
  ...notices
}: ComposerStatusNoticeProps &
  NonNullable<ComposerStatusNoticeProps["chatAuth"]>) {
  const harnesses = useChatHarnesses();
  const projectId = useChatWorkbench((state) => state.project?.id);
  const epoch = useNativeTransitionEpoch();
  const ownerChatId =
    boundChatId ?? page?.chatId ?? useChatWorkbench.getState().activeTabId;
  const refusal = useChatUi(ownerChatId);
  const latestTurn = page?.turns.at(-1);
  const commandRefusal = errorKind === "signInRequired";
  const harness = harnesses.find(
    (entry) => entry.bindingId === refusal?.errorBindingId,
  );
  return (
    <ComposerStatusMessages
      {...notices}
      signInHarness={commandRefusal ? harness : null}
      authRecovery={
        commandRefusal && harness
          ? {
              harnessId: harness.id,
              receivedAt: commandRefusal ? refusal?.errorReceivedAt : null,
              scope: JSON.stringify([
                projectId,
                epoch,
                ownerChatId,
                latestTurn?.id,
              ]),
              onSignedIn: () => {
                clearChatSignInError(ownerChatId, refusal);
              },
            }
          : undefined
      }
    />
  );
}
