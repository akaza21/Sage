import { useMemo, useState } from "react";

import { useAcpPageSelect } from "../../../../app/acp/acpPageSelectors";
import { acpProjectionStoreFor } from "../../../../app/acp/acpProjectionRegistry";
import { useSessionAccessModeStore } from "../../../../app/chat/sessionAccessModeStore";
import {
  useChatWorkbench,
  type ChatWorkbenchView,
} from "../../state/selectors";
import { harnessSignInFailures } from "../../../../services/acpHarnessDesktop";
import type { AcpCommandFailure, SageTurnId } from "../../../../domain/acp";
import type { ChatOwnershipIntent } from "../../../../domain/chatOwnership";
import {
  type AcpActionContext,
  type AcpActionState,
  cancellableTurnId,
  createAcpActionController,
} from "./acpActionController";
import { currentContext } from "./acpActionContext";

export { currentContext };

function ownershipIntent(context: AcpActionContext): ChatOwnershipIntent {
  return {
    projectId: context.scope.projectId,
    ownershipEpoch: context.ownershipEpoch,
    chatId: context.scope.chatId,
    projectGeneration: Number(context.scope.projectGeneration),
    transitionEpoch: Number(context.commandProjectGeneration),
  };
}

/**
 * Per chat, the offer text auto-filled into its empty field and not yet
 * edited, so a failed send's restore (from the composer or the queue)
 * replaces it. Trimmed, as the store matches a sent prompt. Entries are added
 * only by `composerAutoFill.record` (one per open chat, kept while the chrome
 * is unmounted) and dropped by the chrome once the user edits the field.
 */
export const autoFilled = new Map<string, string>();

export function useAcpChatActions(boundChatId?: string | null) {
  const [pendingPrompt, setPendingPrompt] = useState<string | null>(null);
  const configSessionId = useAcpPageSelect(
    boundChatId,
    (page) => page?.sessionConfig?.sageAgentSessionId,
  );
  const configRuntimeEpoch = useAcpPageSelect(
    boundChatId,
    (page) => page?.sessionConfig?.runtimeEpoch,
  );
  const activeCancellableTurnId = useAcpPageSelect(boundChatId, (page) =>
    page ? cancellableTurnId(page) : null,
  );
  const chatUi = (state: ChatWorkbenchView) =>
    state.chatUiById[boundChatId ?? state.activeTabId ?? ""];
  const sending = useChatWorkbench((state) =>
    boundChatId ? (chatUi(state)?.sending ?? false) : state.sending,
  );
  const chatError = useChatWorkbench((state) =>
    boundChatId ? (chatUi(state)?.error ?? null) : state.chatError,
  );
  const errorKind = useChatWorkbench(
    (state) => chatUi(state)?.errorKind ?? null,
  );
  const errorUnavailableReason = useChatWorkbench(
    (state) => chatUi(state)?.errorUnavailableReason ?? null,
  );
  const modeError = useChatWorkbench(
    (state) => chatUi(state)?.modeError ?? null,
  );
  const modeErrorOwner = useChatWorkbench(
    (state) => chatUi(state)?.modeErrorOwner ?? null,
  );
  const modeChanging = useChatWorkbench(
    (state) => chatUi(state)?.modeChanging ?? false,
  );
  const modeOwnerMatches =
    modeErrorOwner?.sessionId === configSessionId &&
    modeErrorOwner?.runtimeEpoch === configRuntimeEpoch;

  const controller = useMemo(
    () =>
      createAcpActionController({
        getContext: () => currentContext(boundChatId),
        onUnscopedRefusal: (message) => {
          const workbench = useChatWorkbench.getState();
          const ownership = workbench.captureChatOwnership(
            boundChatId ?? undefined,
          );
          if (!ownership) return;
          const entry = workbench.chatUiById[ownership.chatId];
          workbench.setChatActionState(ownership, {
            sending: entry?.sending ?? false,
            error: message,
            errorKind: "invalidRequest",
          });
        },
        settleAccessMode: () => useSessionAccessModeStore.getState().settle(),
        applyAuthoritativePage: (scope, authoritativePage) => {
          return acpProjectionStoreFor(boundChatId)
            .getState()
            .applyAuthoritativePage(scope, authoritativePage);
        },
        onStateChange: (state: AcpActionState) => {
          if (state.origin === "chat") {
            setPendingPrompt(state.busy ? (state.pendingPrompt ?? null) : null);
          }
          if (
            !state.scope ||
            state.ownershipEpoch === null ||
            state.transitionEpoch === null
          )
            return;
          const workbench = useChatWorkbench.getState();
          const chat = workbench.chatUiById[state.scope.chatId];
          const accepted = workbench.setChatActionState(
            {
              projectId: state.scope.projectId,
              ownershipEpoch: state.ownershipEpoch,
              chatId: state.scope.chatId,
              projectGeneration: Number(state.scope.projectGeneration),
              transitionEpoch: state.transitionEpoch,
            },
            state.origin === "mode"
              ? {
                  sending: chat?.sending ?? false,
                  error: chat?.error ?? null,
                  modeError: state.error?.message ?? null,
                  modeErrorOwner: state.configOwner,
                  modeChanging: state.busy,
                }
              : {
                  sending: state.busy,
                  error: state.error?.message ?? null,
                  errorKind: state.error?.failure.kind ?? null,
                  errorUnavailableReason:
                    state.error?.failure.kind === "unavailable"
                      ? state.error.failure.reason
                      : null,
                  errorBindingId: state.error ? state.bindingId : null,
                  errorReceivedAt: state.error?.receivedAt,
                },
          );
          if (accepted) harnessSignInFailures.command(state);
        },
        clearComposer: (context, prompt, attachedContext) => {
          const workbench = useChatWorkbench.getState();
          workbench.clearChatComposer(
            ownershipIntent(context),
            prompt,
            attachedContext,
          );
        },
        restoreComposer: (context, prompt, attachedContext) => {
          const workbench = useChatWorkbench.getState();
          const intent = ownershipIntent(context);
          const filled = autoFilled.get(intent.chatId);
          // The restore wins over auto-filled text the user never touched;
          // the clear only applies while the field still holds that text.
          if (filled) workbench.clearChatComposer(intent, filled, []);
          workbench.restoreChatComposer(intent, prompt, attachedContext);
        },
      }),
    [boundChatId],
  );

  return {
    busy: sending,
    pendingPrompt,
    error: chatError,
    errorKind,
    errorUnavailableReason,
    modeError: modeOwnerMatches ? modeError : null,
    modeChanging: modeOwnerMatches && modeChanging,
    cancellableTurnId: activeCancellableTurnId,
    submit: controller.submit,
    runSessionAction: controller.runSessionAction,
    steer: controller.steer,
    cancel: controller.cancel,
    close: controller.close,
    end: controller.end,
    setSessionMode: controller.setSessionMode,
    setSessionConfigOption: controller.setSessionConfigOption,
  } satisfies {
    busy: boolean;
    pendingPrompt: string | null;
    error: string | null;
    errorKind: AcpCommandFailure["kind"] | null;
    errorUnavailableReason:
      Extract<AcpCommandFailure, { kind: "unavailable" }>["reason"] | null;
    modeError: string | null;
    modeChanging: boolean;
    cancellableTurnId: SageTurnId | null;
    submit: typeof controller.submit;
    runSessionAction: typeof controller.runSessionAction;
    steer: typeof controller.steer;
    cancel: typeof controller.cancel;
    close: typeof controller.close;
    end: typeof controller.end;
    setSessionMode: typeof controller.setSessionMode;
    setSessionConfigOption: typeof controller.setSessionConfigOption;
  };
}
