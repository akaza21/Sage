import { validateAttachedContexts } from "../../../../domain/attachedContext";
import type { AttachedContext } from "../../../../domain/attachedContext";
import type {
  AcpChatPage,
  AcpConfigValue,
  AcpSessionAction,
  AgentSessionProjection,
  ClientIntentId,
  CuratedBindingId,
  CuratedModelId,
  SageTurnId,
  SendAcpTurnRequest,
  StagedSelection,
} from "../../../../domain/acp";
import type {
  AcpProjectionScope,
  ProjectionCommitDisposition,
} from "../state/acpProjectionStore";
import { chatAccessDraftPort } from "../../state/chatAccessDraftPort";
import { AcpDesktopError, acpDesktop } from "../../../../services/acpDesktop";
import { currentSession } from "../turns/acpTurnState";
import {
  IDLE_ATTACHMENT_PROMPT,
  createActionProjectionCommit,
  sameScope,
  typedError,
} from "./acpActionProjection";
import { createClientIntentFactory } from "./clientIntent";
import { currentNonterminalTurn } from "../turns/currentNonterminalTurn";
import type {
  FirstCommandHold,
  SlashCommandPort,
} from "../../commands/slashCommandTurn";

import type {
  AcpActionCommands,
  AcpActionContext,
  AcpActionOrigin,
  AcpActionOutcome,
  AcpActionState,
} from "./acpActionTypes";
export type {
  AcpActionCommands,
  AcpActionContext,
  AcpActionOrigin,
  AcpActionOutcome,
  AcpActionState,
};
export { cancellableTurnId } from "../turns/acpTurnState";

const MAX_CONCURRENT_CHAT_ACTIONS = 8;

interface AcpActionDependencies {
  commands?: AcpActionCommands;
  slashCommands?: SlashCommandPort;
  getContext: () => AcpActionContext | null;
  onUnscopedRefusal?: (message: string) => void;
  settleAccessMode?: () => Promise<boolean>;
  applyAuthoritativePage: (
    scope: AcpProjectionScope,
    page: AcpChatPage,
  ) => ProjectionCommitDisposition;
  onStateChange?: (state: AcpActionState) => void;
  clearComposer?: (
    context: AcpActionContext,
    prompt: string,
    attachedContext: readonly AttachedContext[],
  ) => void;
  restoreComposer?: (
    context: AcpActionContext,
    prompt: string,
    attachedContext: readonly AttachedContext[],
  ) => void;
  createIntentId?: () => ClientIntentId;
}

type AcpActionPresentation = Pick<
  AcpActionState,
  "busy" | "pendingPrompt" | "cancellingTurnId" | "error" | "bindingId"
>;

function configOwner(page: AcpChatPage): {
  sessionId: string;
  runtimeEpoch: string;
} | null {
  const config = page.sessionConfig;
  return config
    ? {
        sessionId: config.sageAgentSessionId,
        runtimeEpoch: config.runtimeEpoch,
      }
    : null;
}

function localFailure(message: string): AcpDesktopError {
  return new AcpDesktopError({ kind: "invalidRequest", message });
}

function scopeKey(context: AcpActionContext): string {
  return `${context.scope.projectId}\0${context.scope.chatId}\0${context.ownershipEpoch}`;
}

const NOT_READY_ERROR =
  "This chat is not ready to send. Reload it and try again.";

function requireSelectedSession(
  page: AcpChatPage,
  bindingId: CuratedBindingId,
  modelId: CuratedModelId | null,
): AgentSessionProjection {
  const session = currentSession(page);
  if (!session) throw localFailure(NOT_READY_ERROR);
  if (session.bindingId !== bindingId || session.modelId !== modelId) {
    throw localFailure(
      "The session does not match the selected harness and model.",
    );
  }
  return session;
}

function definitePromptNonDispatch(error: AcpDesktopError): boolean {
  const kind = error.failure.promptDispatch;
  if (kind) return kind === "notStarted";
  const fk = error.failure.kind;
  return fk !== "recoveryRequired" && fk !== "internal";
}

export function createAcpActionController(dependencies: AcpActionDependencies) {
  const commands = dependencies.commands ?? acpDesktop;
  const nextIntentId =
    dependencies.createIntentId ?? createClientIntentFactory();
  const activeScopes = new Set<string>();

  const { getContext } = dependencies;
  const emitState = (
    captured: AcpActionContext,
    origin: AcpActionOrigin,
    presentation: AcpActionPresentation,
  ) => {
    dependencies.onStateChange?.({
      bindingId: currentSession(captured.page)?.bindingId,
      scope: captured.scope,
      ownershipEpoch: captured.ownershipEpoch,
      transitionEpoch: Number(captured.commandProjectGeneration),
      origin,
      configOwner: origin === "mode" ? configOwner(captured.page) : null,
      ...presentation,
    });
  };
  const emitError = (
    captured: AcpActionContext,
    origin: AcpActionOrigin,
    error: AcpDesktopError,
  ): AcpActionOutcome => {
    emitState(captured, origin, { busy: false, cancellingTurnId: null, error });
    return "rejected";
  };

  const apply = createActionProjectionCommit(dependencies);

  const enqueue = (
    captured: AcpActionContext,
    origin: AcpActionOrigin,
    action: (
      updateState: (next: Partial<AcpActionPresentation>) => void,
    ) => Promise<AcpActionOutcome>,
    initialPendingPrompt: string | null = null,
  ): Promise<AcpActionOutcome> => {
    const key = scopeKey(captured);
    const scopeBusy = activeScopes.has(key);
    if (scopeBusy || activeScopes.size >= MAX_CONCURRENT_CHAT_ACTIONS) {
      return Promise.resolve(
        emitError(
          captured,
          origin,
          new AcpDesktopError({
            kind: "capacity",
            resource: "queue",
            limit: scopeBusy ? 1 : MAX_CONCURRENT_CHAT_ACTIONS,
            message: scopeBusy
              ? "Another action is already in progress for this chat."
              : "Too many chat actions are already in progress.",
          }),
        ),
      );
    }
    let presentation: AcpActionPresentation = {
      busy: true,
      cancellingTurnId: null,
      error: null,
      ...(initialPendingPrompt && { pendingPrompt: initialPendingPrompt }),
    };
    const updateState = (next: Partial<AcpActionPresentation>) => {
      presentation = { ...presentation, ...next };
      emitState(captured, origin, presentation);
    };
    activeScopes.add(key);
    emitState(captured, origin, presentation);
    return Promise.resolve()
      .then(() =>
        sameScope(getContext(), captured)
          ? action(updateState)
          : ("ignoredStale" as const),
      )
      .finally(() => {
        activeScopes.delete(key);
        updateState({ busy: false, pendingPrompt: null });
      });
  };

  const submit = async (
    prompt: string,
    attachedContext: readonly AttachedContext[],
    bindingId: CuratedBindingId,
    modelId: CuratedModelId | null,
    staged?: StagedSelection,
    // A new chat's first send naming a curated built-in command.
    firstCommand?: FirstCommandHold,
  ): Promise<AcpActionOutcome> => {
    const captured = getContext();
    const normalizedPrompt = prompt.trim();
    // Refused before anything is sent; a scoped chat shows why.
    const refuse = (message: string): AcpActionOutcome =>
      captured
        ? emitError(captured, "chat", localFailure(message))
        : "rejected";
    let boundedContext: readonly AttachedContext[];
    try {
      boundedContext = validateAttachedContexts(attachedContext);
    } catch (error) {
      return refuse(
        error instanceof Error ? error.message : "Attached context is invalid.",
      );
    }
    if (!captured) {
      dependencies.onUnscopedRefusal?.(NOT_READY_ERROR);
      return "rejected";
    }
    if (!normalizedPrompt && !boundedContext.length && !staged)
      return refuse("Enter a message before sending.");
    if (currentNonterminalTurn(captured.page))
      return refuse(
        "Wait for the current turn to finish before sending a follow-up.",
      );
    const initialPendingPrompt =
      normalizedPrompt && !normalizedPrompt.startsWith("/")
        ? normalizedPrompt
        : null;
    return enqueue(
      captured,
      "chat",
      async (updateState) => {
        let page = getContext()?.page ?? captured.page;
        let promptCallStarted = false;
        try {
          if (
            dependencies.settleAccessMode &&
            !(await dependencies.settleAccessMode())
          ) {
            throw localFailure(
              "The permission mode could not be confirmed, so nothing was sent.",
            );
          }
          const baseRequest = () => ({
            ...captured.scope,
            projectGeneration: captured.commandProjectGeneration,
            expectedProjectionRevision: page.projectionRevision,
            clientIntentId: nextIntentId(),
          });
          const advanceSession = (result: Parameters<typeof apply>[1]) => {
            const applied = apply(captured, result);
            return applied
              ? requireSelectedSession((page = applied), bindingId, modelId)
              : null;
          };
          let session = currentSession(page);
          if (
            session?.bindingId !== bindingId ||
            session?.modelId !== modelId
          ) {
            const started = await commands.startSession({
              ...baseRequest(),
              bindingId,
              modelId,
              ...(session && { replaceHead: true }),
              ...chatAccessDraftPort.effort?.(
                captured.scope,
                bindingId,
                modelId,
              ),
            });
            chatAccessDraftPort.spendEffort?.(captured.scope.chatId);
            if (!(session = advanceSession(started))) return "ignoredStale";
            // Access chosen before the session existed is given to it first.
            await chatAccessDraftPort.spend?.(captured.scope.chatId, session);
          }

          if (session.residency === "cold") {
            if (!session.nextRuntimeEpoch) {
              throw localFailure("The session cannot be activated.");
            }
            const activated = await commands.activateSession({
              ...baseRequest(),
              sessionId: session.id,
              runtimeEpoch: session.nextRuntimeEpoch,
            });
            if (!(session = advanceSession(activated))) return "ignoredStale";
          }

          // Every path above already checked the session against the selection.
          if (!session.runtimeEpoch || !session.capabilities.prompt) {
            throw new AcpDesktopError({
              kind: "unavailable",
              reason: "capabilityUnavailable",
              message: "This session cannot accept a prompt.",
            });
          }
          const request: SendAcpTurnRequest = {
            ...baseRequest(),
            target: "session",
            sessionId: session.id,
            runtimeEpoch: session.runtimeEpoch,
            prompt: normalizedPrompt || IDLE_ATTACHMENT_PROMPT,
            ...(boundedContext.length > 0
              ? { attachedContext: boundedContext }
              : {}),
            ...(staged ? { staged } : {}),
          };
          const runCommand = normalizedPrompt.startsWith("/")
            ? await (
                await import("../../commands/ComposerSlashController")
              ).slashCommandTurn(
                request,
                nextIntentId,
                dependencies.slashCommands,
                firstCommand,
              )
            : null;
          // The composer took a terminal-only command; nothing is sent.
          if (runCommand === false) return "applied";
          dependencies.clearComposer?.(
            captured,
            normalizedPrompt,
            boundedContext,
          );
          promptCallStarted = true;
          const sent = await (runCommand?.() ?? commands.sendTurn(request));
          return apply(captured, sent) ? "applied" : "ignoredStale";
        } catch (value) {
          const error = typedError(value);
          updateState({ error, bindingId });
          if (!promptCallStarted || definitePromptNonDispatch(error)) {
            dependencies.restoreComposer?.(
              captured,
              normalizedPrompt,
              boundedContext,
            );
          }
          return "rejected";
        }
      },
      initialPendingPrompt,
    );
  };

  let sessionActionsPromise: Promise<
    ReturnType<typeof import("./acpSessionActions").createAcpSessionActions>
  > | null = null;
  const loadSessionActions = () =>
    (sessionActionsPromise ??= import("./acpSessionActions").then(
      ({ createAcpSessionActions }) =>
        createAcpSessionActions({
          ...commands,
          steerTurn: commands.steerTurn ?? acpDesktop.steerTurn,
          getContext,
          enqueue,
          apply,
          sameScope,
          nextIntentId,
        }),
    ));

  return {
    submit,
    runSessionAction: (action: AcpSessionAction): Promise<AcpActionOutcome> =>
      import("../controls/sessionAction").then(
        ({ createSessionActionRunner }) =>
          createSessionActionRunner({
            getContext,
            enqueue,
            apply,
            nextIntentId,
            run: commands.runSessionAction ?? acpDesktop.runSessionAction,
          })(action),
      ),
    steer: (
      prompt: string,
      attachedContext: readonly AttachedContext[],
      queuedMessageId?: ClientIntentId,
    ) =>
      loadSessionActions().then((s) =>
        s.steer(prompt, attachedContext, queuedMessageId),
      ),
    cancel: (turnId: SageTurnId) =>
      loadSessionActions().then((s) => s.cancel(turnId)),
    close: () => loadSessionActions().then((s) => s.close()),
    end: () => loadSessionActions().then((s) => s.end()),
    setSessionMode: (modeId: string) =>
      loadSessionActions().then((s) => s.setSessionMode(modeId)),
    setSessionConfigOption: (configId: string, value: AcpConfigValue) =>
      loadSessionActions().then((s) =>
        s.setSessionConfigOption(configId, value),
      ),
  };
}
