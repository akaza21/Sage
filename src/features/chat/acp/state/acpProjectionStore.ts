import { create } from "zustand";
import type { AcpSessionConfigChangedV1 } from "../../../../domain/acp/acpSessionConfig";
import {
  configNoticeMatches,
  preserveNewerConfig,
  sameRevisionOwner,
} from "./acpSessionConfigMailbox";

import type {
  AcpChatPage,
  AcpPageCursor,
  AcpProjectionChangedEvent,
  AcpProjectionDeltaEvent,
} from "../../../../domain/acp";
import {
  evictCachedAcpPage,
  peekCachedAcpPage,
  writeCachedAcpPage,
} from "./acpProjectionCache";
import {
  compareDecimalRevision,
  mergeHistoryPage,
  mergeNewestPage,
  retainUnchangedTurns,
  sameNoticeTuple,
} from "./acpProjectionMerge";
import {
  MAX_RETAINED_BYTES,
  MAX_RETAINED_ITEMS,
  MAX_RETAINED_TURNS,
  trimToByteLimit,
} from "./acpProjectionBytes";
import {
  errorField,
  loadSlot,
  rejectedRevision,
  type AcpPageLoadIntent,
  type AcpProjectionScope,
  type ProjectionCommitDisposition,
} from "./acpProjectionLoads";

export type { AcpProjectionScope, ProjectionCommitDisposition };

export { MAX_RETAINED_BYTES, MAX_RETAINED_ITEMS, MAX_RETAINED_TURNS };

const MAX_REQUEST_SEQUENCE = Number.MAX_SAFE_INTEGER;

type ProjectionNoticeDisposition =
  "queued" | "coalesced" | "ignoredStale" | "requiresBootstrap";

type ProjectionDeltaDisposition =
  "applied" | "ignoredStale" | "requiresRefresh";

interface AcpProjectionState {
  scope: AcpProjectionScope | null;
  page: AcpChatPage | null;
  retainedBytes: number;
  retentionIncomplete: boolean;
  activeLoad: AcpPageLoadIntent | null;
  /** Kept apart from `activeLoad` so a newest-page refresh never drops it. */
  historyLoad: AcpPageLoadIntent | null;
  requestSequence: number;
  pendingChange: AcpProjectionChangedEvent | null;
  lastDelta: { sessionId: string; projectionRevision: string } | null;
  pendingConfigChange: AcpSessionConfigChangedV1 | null;
  enqueueSessionConfigChange: (
    scope: AcpProjectionScope,
    event: AcpSessionConfigChangedV1,
  ) => ProjectionNoticeDisposition;
  takeSessionConfigChange: () => AcpSessionConfigChangedV1 | null;
  error: string | null;
  /** Kept apart from `error` so a refresh and a history load never clear
   * each other's. */
  historyError: string | null;
  loadNonce: number;
  activateScope: (scope: AcpProjectionScope) => void;
  requestReload: () => void;
  beginPageLoad: (cursor: AcpPageCursor | null) => AcpPageLoadIntent;
  completePageLoad: (
    intent: AcpPageLoadIntent,
    page: AcpChatPage,
  ) => ProjectionCommitDisposition;
  failPageLoad: (intent: AcpPageLoadIntent, message: string) => boolean;
  failRefresh: (message: string) => void;
  applyAuthoritativePage: (
    scope: AcpProjectionScope,
    page: AcpChatPage,
  ) => ProjectionCommitDisposition;
  applyProjectionDelta: (
    event: AcpProjectionDeltaEvent | readonly AcpProjectionDeltaEvent[],
    patchPage: (
      current: AcpChatPage,
      event: AcpProjectionDeltaEvent,
    ) => AcpChatPage | null,
  ) => ProjectionDeltaDisposition;
  enqueueProjectionChange: (
    event: AcpProjectionChangedEvent,
  ) => ProjectionNoticeDisposition;
  takeProjectionChange: () => AcpProjectionChangedEvent | null;
  clear: (keepCache?: boolean) => void;
}

function sameScope(
  left: AcpProjectionScope | null,
  right: AcpProjectionScope,
): boolean {
  return (
    left?.projectId === right.projectId &&
    left.projectGeneration === right.projectGeneration &&
    left.chatId === right.chatId
  );
}

/**
 * Past the retention caps the newest page alone is shown, so trimming never
 * leaves a gap behind a cursor that skips it.
 */
function retainNewest(current: AcpChatPage | null, page: AcpChatPage) {
  const retained = trimToByteLimit(
    preserveNewerConfig(current, mergeNewestPage(current, page)),
  );
  if (!retained.retentionIncomplete || !current) return retained;
  return trimToByteLimit(
    preserveNewerConfig(current, mergeNewestPage(null, page)),
  );
}

const initialState = {
  scope: null as AcpProjectionScope | null,
  page: null as AcpChatPage | null,
  retainedBytes: 0,
  retentionIncomplete: false,
  activeLoad: null as AcpPageLoadIntent | null,
  historyLoad: null as AcpPageLoadIntent | null,
  requestSequence: 0,
  pendingChange: null as AcpProjectionChangedEvent | null,
  lastDelta: null as { sessionId: string; projectionRevision: string } | null,
  pendingConfigChange: null as AcpSessionConfigChangedV1 | null,
  error: null as string | null,
  historyError: null as string | null,
  loadNonce: 0,
};

export function createAcpProjectionStore(options?: { sharedCache?: boolean }) {
  const sharedCache = options?.sharedCache ?? false;
  return create<AcpProjectionState>((set, get) => {
    const commitPage = (
      state: AcpProjectionState,
      page: AcpChatPage,
      retainedBytes: number,
      incomplete: boolean,
      extra: Partial<AcpProjectionState>,
    ) => {
      const retentionIncomplete = state.retentionIncomplete || incomplete;
      if (sharedCache)
        writeCachedAcpPage({ page, retainedBytes, retentionIncomplete });
      set({ page, retainedBytes, retentionIncomplete, ...extra });
    };
    const takePending = <K extends "pendingChange" | "pendingConfigChange">(
      key: K,
    ) => {
      const pending = get()[key];
      if (pending) set({ [key]: null });
      return pending;
    };
    const staleIntent = (s: AcpProjectionState, i: AcpPageLoadIntent) =>
      s[loadSlot(i)]?.requestSequence !== i.requestSequence ||
      !sameScope(s.scope, i);
    const sameChatScope = (
      s: AcpProjectionState,
      e: { projectId: string; chatId: string },
    ) => s.scope?.projectId === e.projectId && s.scope.chatId === e.chatId;
    return {
      ...initialState,

      activateScope: (scope) => {
        const state = get();
        if (sameScope(state.scope, scope)) return;
        const sameChat =
          state.page &&
          state.page.projectId === scope.projectId &&
          state.page.chatId === scope.chatId
            ? {
                page: state.page,
                retainedBytes: state.retainedBytes,
                retentionIncomplete: state.retentionIncomplete,
              }
            : sharedCache
              ? peekCachedAcpPage(scope.projectId, scope.chatId)
              : null;
        set({
          ...initialState,
          scope,
          ...(sameChat ?? {}),
          requestSequence: state.requestSequence,
          loadNonce: state.loadNonce,
        });
      },

      requestReload: () => {
        set({ error: null, loadNonce: get().loadNonce + 1 });
      },

      beginPageLoad: (cursor) => {
        const scope = get().scope;
        if (!scope) throw new Error("ACP projection scope is not active");
        const sequence = get().requestSequence;
        if (
          !Number.isSafeInteger(sequence) ||
          sequence >= MAX_REQUEST_SEQUENCE
        ) {
          throw new Error("ACP projection request limit reached; restart Sage");
        }
        const intent: AcpPageLoadIntent = {
          ...scope,
          requestSequence: sequence + 1,
          cursor,
        };
        set({
          [loadSlot(intent)]: intent,
          requestSequence: intent.requestSequence,
          [errorField(intent)]: null,
        });
        return intent;
      },

      completePageLoad: (intent, page) => {
        const state = get();
        const settled = {
          [loadSlot(intent)]: null,
          [errorField(intent)]: null,
        };
        if (
          staleIntent(state, intent) ||
          page.projectId !== intent.projectId ||
          page.chatId !== intent.chatId
        ) {
          return "ignoredStaleIntent";
        }

        const rejected = rejectedRevision(state.page, intent, page);
        if (rejected) {
          set(settled);
          return rejected;
        }

        if (!intent.cursor && !sameRevisionOwner(state.page, page)) {
          set(settled);
          return "ignoredStaleIntent";
        }
        const source =
          intent.cursor && state.page
            ? mergeHistoryPage(state.page, page, intent.cursor)
            : null;
        const retained = source
          ? trimToByteLimit(preserveNewerConfig(state.page, source))
          : retainNewest(state.page, page);
        commitPage(
          state,
          retainUnchangedTurns(state.page, retained.page),
          retained.retainedBytes,
          retained.retentionIncomplete,
          settled,
        );
        return "accepted";
      },

      failPageLoad: (intent, message) => {
        const state = get();
        if (staleIntent(state, intent)) return false;
        set({ [loadSlot(intent)]: null, [errorField(intent)]: message });
        return true;
      },

      failRefresh: (message) => {
        set({ error: message });
      },

      applyAuthoritativePage: (scope, page) => {
        const state = get();
        if (
          !sameScope(state.scope, scope) ||
          page.projectId !== scope.projectId ||
          page.chatId !== scope.chatId
        ) {
          return "ignoredStaleIntent";
        }
        if (state.page) {
          const comparison = compareDecimalRevision(
            page.projectionRevision,
            state.page.projectionRevision,
          );
          if (comparison === null) return "ignoredInvalidRevision";
          if (comparison < 0) return "ignoredStaleRevision";
        }
        if (!sameRevisionOwner(state.page, page)) return "ignoredStaleIntent";
        const retained = retainNewest(state.page, page);
        commitPage(
          state,
          retainUnchangedTurns(state.page, retained.page),
          retained.retainedBytes,
          retained.retentionIncomplete,
          { activeLoad: null, error: null },
        );
        return "accepted";
      },

      applyProjectionDelta: (input, patchPage) => {
        const state = get();
        let page = state.page;
        let lastDelta = state.lastDelta;
        let disposition: ProjectionDeltaDisposition = "ignoredStale";
        for (const event of Array.isArray(input) ? input : [input]) {
          if (!sameChatScope(state, event)) continue;
          if (!page) return "requiresRefresh";
          const cmp = compareDecimalRevision(
            event.projectionRevision,
            page.projectionRevision,
          );
          if (cmp === null || cmp <= 0) continue;
          const patched = patchPage(page, event);
          if (!patched) return "requiresRefresh";
          page = patched;
          lastDelta = {
            sessionId: event.sessionId,
            projectionRevision: event.projectionRevision,
          };
          disposition = "applied";
        }
        if (disposition !== "applied" || !page) return disposition;
        const retained = trimToByteLimit(page);
        commitPage(
          state,
          retained.page,
          retained.retainedBytes,
          retained.retentionIncomplete,
          { lastDelta, error: null },
        );
        return "applied";
      },

      enqueueProjectionChange: (event) => {
        const state = get();
        if (!sameChatScope(state, event)) return "ignoredStale";
        if (
          state.lastDelta?.sessionId === event.sessionId &&
          (compareDecimalRevision(
            event.projectionRevision,
            state.lastDelta.projectionRevision,
          ) ?? -1) <= 0
        )
          return "ignoredStale";
        const pending = state.pendingChange;
        if (!pending) {
          set({ pendingChange: event });
          return "queued";
        }
        if (!sameNoticeTuple(pending, event)) return "requiresBootstrap";
        const cmp = compareDecimalRevision(
          event.projectionRevision,
          pending.projectionRevision,
        );
        if (cmp === null || cmp <= 0) return "ignoredStale";
        set({ pendingChange: event });
        return "coalesced";
      },

      takeProjectionChange: () => takePending("pendingChange"),

      enqueueSessionConfigChange: (scope, event) => {
        const state = get();
        if (
          !sameScope(state.scope, scope) ||
          !configNoticeMatches(state.scope, state.page, event)
        )
          return "ignoredStale";
        const revision = state.page?.sessionConfig?.configRevision;
        if (
          revision &&
          (compareDecimalRevision(event.configRevision, revision) ?? -1) <= 0
        )
          return "ignoredStale";
        const pending = state.pendingConfigChange;
        if (
          pending &&
          pending.sageAgentSessionId === event.sageAgentSessionId &&
          pending.runtimeEpoch === event.runtimeEpoch &&
          (compareDecimalRevision(
            event.configRevision,
            pending.configRevision,
          ) ?? -1) <= 0
        )
          return "ignoredStale";
        set({ pendingConfigChange: event });
        return pending ? "coalesced" : "queued";
      },
      takeSessionConfigChange: () => takePending("pendingConfigChange"),
      clear: (keepCache = false) => {
        const state = get();
        if (sharedCache && !keepCache && state.scope) {
          evictCachedAcpPage(state.scope.projectId, state.scope.chatId);
        }
        set({ ...initialState, requestSequence: state.requestSequence });
      },
    };
  });
}

export type AcpProjectionStore = ReturnType<typeof createAcpProjectionStore>;

export const useAcpProjectionStore = createAcpProjectionStore({
  sharedCache: true,
});
