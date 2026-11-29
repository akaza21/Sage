import { validateAttachedContexts } from "../../../domain/attachedContext";
import type { AttachedContext } from "../../../domain/attachedContext";
import type {
  AcpChatPage,
  AcpConfigValue,
  AcpMutationResult,
  CancelAcpTurnRequest,
  ClientIntentId,
  CloseAcpSessionRequest,
  EndAcpSessionRequest,
  SageTurnId,
  SteerAcpTurnRequest,
} from "../../../domain/acp";
import { AcpDesktopError } from "../../../services/acpDesktop";
import type { acpDesktop } from "../../../services/acpDesktop";
import type {
  AcpActionContext,
  AcpActionOrigin,
  AcpActionOutcome,
  AcpActionState,
} from "./acpActionController";
import { cancellableTurnId, currentSession } from "./acpTurnState";
import { currentNonterminalTurn } from "./currentNonterminalTurn";

interface SessionActionDependencies {
  getContext: () => AcpActionContext | null;
  enqueue: (
    captured: AcpActionContext,
    origin: AcpActionOrigin,
    action: (
      updateState: (
        next: Partial<
          Pick<AcpActionState, "busy" | "cancellingTurnId" | "error">
        >,
      ) => void,
    ) => Promise<AcpActionOutcome>,
  ) => Promise<AcpActionOutcome>;
  apply: (
    captured: AcpActionContext,
    result: AcpMutationResult,
  ) => AcpChatPage | null;
  sameScope: (
    context: AcpActionContext | null,
    expected: AcpActionContext,
  ) => context is AcpActionContext;
  nextIntentId: () => ClientIntentId;
  cancelTurn: (request: CancelAcpTurnRequest) => Promise<AcpMutationResult>;
  steerTurn: (request: SteerAcpTurnRequest) => Promise<AcpMutationResult>;
  closeSession: (request: CloseAcpSessionRequest) => Promise<AcpMutationResult>;
  endSession: (request: EndAcpSessionRequest) => Promise<AcpMutationResult>;
  setSessionMode?: typeof acpDesktop.setSessionMode;
  setSessionConfigOption?: typeof acpDesktop.setSessionConfigOption;
  queueSessionConfigChoice?: typeof acpDesktop.queueSessionConfigChoice;
}

export function typedError(error: unknown): AcpDesktopError {
  if (error instanceof AcpDesktopError) return error;
  return new AcpDesktopError({
    kind: "internal",
    message: "The ACP action failed safely.",
  });
}

// The fields every live-session command carries.
function sessionRequest<SessionId, Epoch>(
  captured: AcpActionContext,
  page: AcpChatPage,
  sessionId: SessionId,
  runtimeEpoch: Epoch,
  clientIntentId: ClientIntentId,
) {
  return {
    ...captured.scope,
    projectGeneration: captured.commandProjectGeneration,
    expectedProjectionRevision: page.projectionRevision,
    clientIntentId,
    sessionId,
    runtimeEpoch,
  };
}

export function createAcpSessionActions(
  dependencies: SessionActionDependencies,
) {
  const steer = async (
    prompt: string,
    attachedContext: readonly AttachedContext[],
    queuedMessageId?: ClientIntentId,
  ): Promise<AcpActionOutcome> => {
    const captured = dependencies.getContext();
    if (!captured) return "rejected";
    let boundedContext: readonly AttachedContext[];
    try {
      boundedContext = validateAttachedContexts(attachedContext);
    } catch {
      return "rejected";
    }
    // An attachment-only (queued) steer carries the idle-send prompt.
    const normalizedPrompt =
      prompt.trim() ||
      (boundedContext.length ? "Please respond to the attached context." : "");
    const active = currentNonterminalTurn(captured.page);
    const session = currentSession(captured.page);
    if (
      !normalizedPrompt ||
      !active ||
      !session?.runtimeEpoch ||
      !session.capabilities?.activeTurnSteer
    )
      return "rejected";
    return dependencies.enqueue(captured, "chat", async (updateState) => {
      const current = dependencies.getContext();
      if (!dependencies.sameScope(current, captured)) return "ignoredStale";
      const currentTurn = currentNonterminalTurn(current.page);
      const currentSessionValue = currentSession(current.page);
      if (
        currentTurn?.id !== active.id ||
        !currentSessionValue?.runtimeEpoch ||
        !currentSessionValue.capabilities?.activeTurnSteer
      )
        return "rejected";
      const request: SteerAcpTurnRequest = {
        ...sessionRequest(
          captured,
          current.page,
          currentSessionValue.id,
          currentSessionValue.runtimeEpoch,
          queuedMessageId ?? dependencies.nextIntentId(),
        ),
        turnId: currentTurn.id,
        expectedTurnRevision: currentTurn.revision,
        prompt: normalizedPrompt,
        ...(boundedContext.length > 0
          ? { attachedContext: boundedContext }
          : {}),
      };
      try {
        const sent = await dependencies.steerTurn(request);
        dependencies.apply(captured, sent);
        return dependencies.sameScope(dependencies.getContext(), captured)
          ? "applied"
          : "ignoredStale";
      } catch (value) {
        if (
          value instanceof AcpDesktopError &&
          value.failure.kind === "conflict" &&
          value.failure.resource === "steerOutcomeUnknown"
        ) {
          return "outcomeUnknown";
        }
        updateState({ error: typedError(value) });
        return "rejected";
      }
    });
  };
  const runScoped = (
    captured: AcpActionContext,
    origin: "chat" | "mode",
    run: (
      context: NonNullable<ReturnType<typeof dependencies.getContext>>,
      updateState: Parameters<Parameters<typeof dependencies.enqueue>[2]>[0],
    ) => Promise<
      | Parameters<typeof dependencies.apply>[1]
      | "ignoredStale"
      | "rejected"
      | undefined
    >,
    onFinally?: (
      updateState: Parameters<Parameters<typeof dependencies.enqueue>[2]>[0],
    ) => void,
  ): Promise<AcpActionOutcome> =>
    dependencies.enqueue(captured, origin, async (updateState) => {
      const context = dependencies.getContext();
      if (!dependencies.sameScope(context, captured)) return "ignoredStale";
      try {
        const result = await run(context, updateState);
        if (result === "ignoredStale" || result === "rejected") return result;
        if (!result) return "rejected";
        return dependencies.apply(captured, result)
          ? "applied"
          : "ignoredStale";
      } catch (value) {
        updateState({ error: typedError(value) });
        return "rejected";
      } finally {
        onFinally?.(updateState);
      }
    });

  const cancel = async (turnId: SageTurnId): Promise<AcpActionOutcome> => {
    const captured = dependencies.getContext();
    if (!captured || cancellableTurnId(captured.page) !== turnId) {
      return "rejected";
    }
    return runScoped(
      captured,
      "chat",
      (context, updateState) => {
        const session = currentSession(context.page);
        const turn = context.page.turns.find(
          (candidate) => candidate.id === turnId,
        );
        if (
          !session?.runtimeEpoch ||
          !turn ||
          cancellableTurnId(context.page) !== turnId
        ) {
          return Promise.resolve("rejected");
        }
        updateState({ cancellingTurnId: turnId });
        return dependencies.cancelTurn({
          ...sessionRequest(
            captured,
            context.page,
            session.id,
            session.runtimeEpoch,
            dependencies.nextIntentId(),
          ),
          turnId,
          expectedTurnState: turn.state,
          expectedTurnRevision: turn.revision,
        });
      },
      (updateState) => updateState({ cancellingTurnId: null }),
    );
  };

  const finishSession = async (close: boolean): Promise<AcpActionOutcome> => {
    const captured = dependencies.getContext();
    const session = captured ? currentSession(captured.page) : null;
    if (
      !captured ||
      !session?.runtimeEpoch ||
      Boolean(session.capabilities.closeSession) !== close
    ) {
      return "rejected";
    }
    return runScoped(captured, "chat", (context) => {
      const current = currentSession(context.page);
      if (
        !current?.runtimeEpoch ||
        Boolean(current.capabilities.closeSession) !== close
      ) {
        return Promise.resolve("rejected");
      }
      return (close ? dependencies.closeSession : dependencies.endSession)(
        sessionRequest(
          captured,
          context.page,
          current.id,
          current.runtimeEpoch,
          dependencies.nextIntentId(),
        ),
      );
    });
  };

  type Mutation =
    { modeId: string } | { configId: string; value: AcpConfigValue };
  /**
   * A choice on a restored config is stored, not sent: the restore applies it
   * before the next prompt, so no runtime starts for it.
   */
  const queue = (
    captured: AcpActionContext,
    sessionId: string,
    choice: Mutation,
  ): Promise<AcpActionOutcome> =>
    runScoped(captured, "mode", async (context) => {
      const restored = context.page.restoredSessionConfig;
      const session =
        currentSession(context.page) ??
        (restored?.awaiting === "start"
          ? context.page.sessions.find(
              (candidate) => candidate.id === restored.sageAgentSessionId,
            )
          : undefined);
      if (!session || session.id !== sessionId || context.page.sessionConfig)
        return "ignoredStale";
      return dependencies.queueSessionConfigChoice?.({
        ...captured.scope,
        projectGeneration: captured.commandProjectGeneration,
        expectedProjectionRevision: context.page.projectionRevision,
        sessionId: session.id,
        choice,
      });
    });

  const configure = async (mutation: Mutation): Promise<AcpActionOutcome> => {
    const captured = dependencies.getContext();
    const config = captured?.page.sessionConfig;
    const modeId = "modeId" in mutation ? mutation.modeId : null;
    const restored = captured?.page.restoredSessionConfig;
    if (captured && !config && restored)
      return queue(captured, restored.sageAgentSessionId, mutation);
    if (!captured || !config) return "rejected";
    if (
      modeId !== null &&
      (config.removed ||
        !config.modes ||
        !config.modes.availableModes.some((mode) => mode.id === modeId))
    ) {
      return "rejected";
    }
    return runScoped(captured, "mode", async (context) => {
      const session = currentSession(context.page);
      const current = context.page.sessionConfig;
      if (
        !session?.runtimeEpoch ||
        !current ||
        (modeId !== null &&
          (current.removed ||
            !current.modes ||
            !current.modes.availableModes.some(
              (mode) => mode.id === modeId,
            ))) ||
        current.sageAgentSessionId !== config.sageAgentSessionId ||
        current.runtimeEpoch !== config.runtimeEpoch ||
        current.configRevision !== config.configRevision ||
        (modeId !== null && current.modes?.currentModeId === modeId)
      )
        return "ignoredStale";
      const request = {
        ...sessionRequest(
          captured,
          context.page,
          session.id,
          session.runtimeEpoch,
          dependencies.nextIntentId(),
        ),
        expectedConfigRevision: current.configRevision,
      };
      return "modeId" in mutation
        ? dependencies.setSessionMode?.({ ...request, ...mutation })
        : dependencies.setSessionConfigOption?.({ ...request, ...mutation });
    });
  };
  return {
    steer,
    cancel,
    close: () => finishSession(true),
    end: () => finishSession(false),
    setSessionMode: (modeId: string) => configure({ modeId }),
    setSessionConfigOption: (configId: string, value: AcpConfigValue) =>
      configure({ configId, value }),
  };
}
