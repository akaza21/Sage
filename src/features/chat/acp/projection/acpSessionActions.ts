import { acpProjectionStoreFor } from "../../../../app/acp/acpProjectionRegistry";
import { validateAttachedContexts } from "../../../../domain/attachedContext";
import type { AttachedContext } from "../../../../domain/attachedContext";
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
} from "../../../../domain/acp";
import { AcpDesktopError } from "../../../../services/acpDesktop";
import type { acpDesktop } from "../../../../services/acpDesktop";
import type {
  AcpActionContext,
  AcpActionOrigin,
  AcpActionOutcome,
  AcpActionState,
} from "./acpActionTypes";
import { cancellableTurnId, currentSession } from "../turns/acpTurnState";
import { currentNonterminalTurn } from "../turns/currentNonterminalTurn";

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

export const IDLE_ATTACHMENT_PROMPT = "Please respond to the attached context.";

export function createAcpSessionActions(
  dependencies: SessionActionDependencies,
) {
  const { getContext, enqueue, apply, sameScope, nextIntentId } = dependencies;
  // The fields every live-session command carries.
  const sessionReq = <SessionId, Epoch>(
    captured: AcpActionContext,
    page: AcpChatPage,
    session: { id: SessionId; runtimeEpoch: Epoch },
    clientIntentId = nextIntentId(),
  ) => ({
    ...captured.scope,
    projectGeneration: captured.commandProjectGeneration,
    expectedProjectionRevision: page.projectionRevision,
    clientIntentId,
    sessionId: session.id,
    runtimeEpoch: session.runtimeEpoch,
  });

  const runScoped = (
    captured: AcpActionContext,
    origin: "chat" | "mode",
    run: (
      context: NonNullable<ReturnType<typeof getContext>>,
      updateState: Parameters<Parameters<typeof enqueue>[2]>[0],
    ) => Promise<Parameters<typeof apply>[1] | AcpActionOutcome | undefined>,
    onFinally?: (
      updateState: Parameters<Parameters<typeof enqueue>[2]>[0],
    ) => void,
  ): Promise<AcpActionOutcome> =>
    enqueue(captured, origin, async (updateState) => {
      const context = getContext();
      if (!sameScope(context, captured)) return "ignoredStale";
      try {
        const result = await run(context, updateState);
        if (typeof result === "string") return result;
        if (!result) return "rejected";
        return apply(captured, result) ? "applied" : "ignoredStale";
      } catch (value) {
        updateState({ error: typedError(value) });
        return "rejected";
      } finally {
        onFinally?.(updateState);
      }
    });

  const steer = async (
    prompt: string,
    attachedContext: readonly AttachedContext[],
    queuedMessageId?: ClientIntentId,
  ): Promise<AcpActionOutcome> => {
    const captured = getContext();
    if (!captured) return "rejected";
    let boundedContext: readonly AttachedContext[];
    try {
      boundedContext = validateAttachedContexts(attachedContext);
    } catch {
      return "rejected";
    }
    const normalizedPrompt =
      prompt.trim() || (boundedContext.length ? IDLE_ATTACHMENT_PROMPT : "");
    const active = currentNonterminalTurn(captured.page);
    const session = currentSession(captured.page);
    if (
      !normalizedPrompt ||
      !active ||
      !session?.runtimeEpoch ||
      !session.capabilities?.activeTurnSteer
    )
      return "rejected";
    return runScoped(captured, "chat", async (current) => {
      const turn = currentNonterminalTurn(current.page);
      const live = currentSession(current.page);
      if (
        turn?.id !== active.id ||
        !live?.runtimeEpoch ||
        !live.capabilities?.activeTurnSteer
      )
        return "rejected";
      try {
        return await dependencies.steerTurn({
          ...sessionReq(
            captured,
            current.page,
            live as {
              id: typeof live.id;
              runtimeEpoch: NonNullable<typeof live.runtimeEpoch>;
            },
            queuedMessageId,
          ),
          turnId: turn.id,
          expectedTurnRevision: turn.revision,
          prompt: normalizedPrompt,
          ...(boundedContext.length ? { attachedContext: boundedContext } : {}),
        });
      } catch (value) {
        if (
          value instanceof AcpDesktopError &&
          value.failure.kind === "conflict" &&
          value.failure.resource === "steerOutcomeUnknown"
        )
          return "outcomeUnknown";
        throw value;
      }
    });
  };

  const cancel = async (turnId: SageTurnId): Promise<AcpActionOutcome> => {
    const captured = getContext();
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
        return dependencies
          .cancelTurn({
            ...sessionReq(
              captured,
              context.page,
              session as {
                id: typeof session.id;
                runtimeEpoch: NonNullable<typeof session.runtimeEpoch>;
              },
            ),
            turnId,
            expectedTurnState: turn.state,
            expectedTurnRevision: turn.revision,
          })
          .catch((value) => {
            if (typedError(value).failure.kind !== "conflict") throw value;
            acpProjectionStoreFor(captured.page.chatId)
              .getState()
              .requestReload();
            updateState({ error: null });
            return "ignoredStale" as const;
          });
      },
      (updateState) => updateState({ cancellingTurnId: null }),
    );
  };

  const finishSession = async (close: boolean): Promise<AcpActionOutcome> => {
    const captured = getContext();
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
        sessionReq(
          captured,
          context.page,
          current as {
            id: typeof current.id;
            runtimeEpoch: NonNullable<typeof current.runtimeEpoch>;
          },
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
    const captured = getContext();
    const config = captured?.page.sessionConfig;
    const modeId = "modeId" in mutation ? mutation.modeId : null;
    const restored = captured?.page.restoredSessionConfig;
    if (captured && !config && restored)
      return queue(captured, restored.sageAgentSessionId, mutation);
    if (!captured || !config) return "rejected";
    const invalidMode = (cfg: typeof config) =>
      modeId !== null &&
      (cfg.removed ||
        !cfg.modes ||
        !cfg.modes.availableModes.some((mode) => mode.id === modeId));
    if (invalidMode(config)) {
      return "rejected";
    }
    return runScoped(captured, "mode", async (context) => {
      const session = currentSession(context.page);
      const current = context.page.sessionConfig;
      if (
        !session?.runtimeEpoch ||
        !current ||
        invalidMode(current) ||
        current.sageAgentSessionId !== config.sageAgentSessionId ||
        current.runtimeEpoch !== config.runtimeEpoch ||
        current.configRevision !== config.configRevision ||
        (modeId !== null && current.modes?.currentModeId === modeId)
      )
        return "ignoredStale";
      const request = {
        ...sessionReq(
          captured,
          context.page,
          session as {
            id: typeof session.id;
            runtimeEpoch: NonNullable<typeof session.runtimeEpoch>;
          },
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
