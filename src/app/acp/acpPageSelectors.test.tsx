import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { createStore, useStore } from "zustand";

import type {
  AcpChatPage,
  AcpItem,
  AcpProjectionDeltaEvent,
  EntityRevision,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SageProjectId,
  SageTurnId,
  TurnProjection,
} from "../../domain/acp";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../domain/acp/acpProjection.fixture";
import { applyDeltaToPage } from "../../features/chat/acp/projection/acpProjectionDelta";
import { useActiveHarnessBrand } from "../../features/chat/harness-controls/useActiveHarnessBrand";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "./acpProjectionRegistry";
import {
  useAcpCurrentSession,
  useAcpPageHead,
  useAcpPageSelect,
  useAcpPageShallow,
  useShallowRead,
} from "./acpPageSelectors";

const projectId = "project-1" as SageProjectId;
const chatId = "chat-1" as SageChatId;
const sessionId = "session-1" as SageAgentSessionId;
const turnId = "turn-1" as SageTurnId;
const scope = {
  projectId,
  projectGeneration: "1" as ProjectGeneration,
  chatId,
};

function item(revision: string, text: string): AcpItem {
  return {
    id: "item-1" as SageItemId,
    projectId,
    chatId,
    sessionId,
    turnId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "streaming",
    revision: revision as EntityRevision,
    createdAt: 100,
    updatedAt: 100,
    terminalAt: null,
    kind: "text",
    toolState: null,
    payload: { role: "assistant", text },
  };
}

function turn(): TurnProjection {
  return {
    id: turnId,
    sessionId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal: 1,
    state: "running",
    revision: "1" as EntityRevision,
    createdAt: 100,
    updatedAt: 100,
    terminalAt: null,
    items: [item("1", "Hel")],
    activities: [],
    browserOperations: [],
    browserOperationsCollapsed: 0,
  };
}

function page(): AcpChatPage {
  return {
    projectId,
    chatId,
    title: "Streaming chat",
    projectionRevision: "1" as ProjectionRevision,
    currentSessionId: sessionId,
    sessions: [
      agentSessionFixture({
        id: sessionId,
        state: "active",
        residency: "hot",
        runtimeEpoch: "1" as RuntimeEpoch,
        capabilities: capabilitySetFixture(),
        projectionRevision: "1" as ProjectionRevision,
      }),
    ],
    turns: [turn()],
    nextCursor: null,
  };
}

function delta(revision: string, text: string): AcpProjectionDeltaEvent {
  return {
    projectId,
    chatId,
    sessionId,
    projectionRevision: revision as ProjectionRevision,
    turnId,
    items: [item(revision, text)],
  };
}

const renders = {
  wholePage: 0,
  head: 0,
  session: 0,
  cursor: 0,
  latestText: 0,
  turnCount: 0,
  harnessBrand: 0,
};
type Probe = keyof typeof renders;

function latestText(value: AcpChatPage | null) {
  const last = value?.turns.at(-1)?.items.at(-1);
  return last?.kind === "text" ? last.payload.text : "";
}

function useWholePageProbe() {
  return useStore(acpProjectionStoreFor(chatId), (state) => state.page)
    ?.projectionRevision;
}
const useHeadProbe = () => useAcpPageHead(chatId)?.title;
const useSessionProbe = () => useAcpCurrentSession(chatId)?.id;
const useCursorProbe = () =>
  useAcpPageSelect(chatId, (p) => p?.nextCursor ?? null);
const useLatestTextProbe = () => useAcpPageSelect(chatId, latestText);
const useTurnCountProbe = () =>
  useAcpPageShallow(chatId, (p) => ({ turns: p?.turns.length ?? 0 })).turns;
const useHarnessBrandProbe = () => useActiveHarnessBrand(chatId);

const PROBES: Record<Probe, () => unknown> = {
  wholePage: useWholePageProbe,
  head: useHeadProbe,
  session: useSessionProbe,
  cursor: useCursorProbe,
  latestText: useLatestTextProbe,
  turnCount: useTurnCountProbe,
  harnessBrand: useHarnessBrandProbe,
};

/** Mounts every probe as its own hook and counts its renders. */
function mountProbes() {
  const mounted = {} as Record<Probe, { result: { current: unknown } }>;
  for (const name of Object.keys(PROBES) as Probe[]) {
    const probe = PROBES[name];
    mounted[name] = renderHook(() => {
      renders[name] += 1;
      return probe();
    });
  }
  return mounted;
}

function resetRenders() {
  for (const key of Object.keys(renders) as Probe[]) renders[key] = 0;
}

beforeEach(() => {
  clearAcpProjectionRegistry();
  const store = acpProjectionStoreFor(chatId);
  store.getState().activateScope(scope);
  store.getState().applyAuthoritativePage(scope, page());
  resetRenders();
});

afterEach(() => {
  clearAcpProjectionRegistry();
});

describe("narrow ACP page selectors (PF-16)", () => {
  it("re-renders only the subscribers whose selected slice a streamed delta moved", () => {
    const probes = mountProbes();
    expect(renders).toEqual({
      wholePage: 1,
      head: 1,
      session: 1,
      cursor: 1,
      latestText: 1,
      turnCount: 1,
      harnessBrand: 1,
    });

    act(() => {
      expect(
        acpProjectionStoreFor(chatId)
          .getState()
          .applyProjectionDelta(delta("2", "Hello"), applyDeltaToPage),
      ).toBe("applied");
    });

    expect(probes.latestText.result.current).toBe("Hello");
    // The whole-page subscriber and the streamed text re-render...
    expect(renders.wholePage).toBe(2);
    expect(renders.latestText).toBe(2);
    // ...while every narrow subscriber is left alone.
    expect(renders.head).toBe(1);
    expect(renders.session).toBe(1);
    expect(renders.cursor).toBe(1);
    expect(renders.turnCount).toBe(1);
    expect(renders.harnessBrand).toBe(1);
  });

  it("stays narrow across a multi-delta stream and still follows a head change", () => {
    mountProbes();
    const store = acpProjectionStoreFor(chatId);
    act(() => {
      store
        .getState()
        .applyProjectionDelta(delta("2", "Hel"), applyDeltaToPage);
    });
    act(() => {
      store
        .getState()
        .applyProjectionDelta(delta("3", "Hello"), applyDeltaToPage);
    });
    act(() => {
      store
        .getState()
        .applyProjectionDelta(delta("4", "Hello, world"), applyDeltaToPage);
    });
    expect(renders.wholePage).toBe(4);
    expect(renders.head).toBe(1);
    expect(renders.session).toBe(1);
    expect(renders.turnCount).toBe(1);

    // An authoritative page with a new title is a head change: the head
    // subscriber follows it, the session subscriber still does not.
    const sessions = store.getState().page!.sessions;
    act(() => {
      store.getState().applyAuthoritativePage(scope, {
        ...page(),
        sessions,
        title: "Renamed",
        projectionRevision: "5" as ProjectionRevision,
      });
    });
    expect(renders.head).toBe(2);
  });

  it("returns no head and no session before a page is loaded", () => {
    clearAcpProjectionRegistry();
    const { result } = renderHook(() => ({
      head: useAcpPageHead("chat-unloaded"),
      session: useAcpCurrentSession("chat-unloaded"),
    }));
    const { head, session } = result.current;
    expect(head).toBeNull();
    expect(session).toBeUndefined();
  });
});

describe("useShallowRead", () => {
  function derived<T>(initial: unknown, read: (value: unknown) => T) {
    const store = createStore(() => ({ value: initial }));
    const hook = renderHook(() =>
      useStore(
        store,
        useShallowRead((state: { value: unknown }) => read(state.value)),
      ),
    );
    return { store, hook };
  }

  it("keeps the previous object or array while every field is unchanged", () => {
    const shared = { id: 1 };
    const object = derived({ a: 1, b: shared }, (v) => ({ ...(v as object) }));
    const firstObject = object.hook.result.current;
    act(() => object.store.setState({ value: { a: 1, b: shared } }));
    expect(object.hook.result.current).toBe(firstObject);
    act(() => object.store.setState({ value: { a: 2, b: shared } }));
    expect(object.hook.result.current).not.toBe(firstObject);
    expect(object.hook.result.current).toEqual({ a: 2, b: shared });

    const list = derived([1, shared], (v) => [...(v as unknown[])]);
    const firstList = list.hook.result.current;
    act(() => list.store.setState({ value: [1, shared] }));
    expect(list.hook.result.current).toBe(firstList);
    act(() => list.store.setState({ value: [1, shared, 3] }));
    expect(list.hook.result.current).toEqual([1, shared, 3]);
  });

  it("compares Maps and Sets by identity and objects with different keys as changed", () => {
    const map = derived(new Map([["a", 1]]), (v) => v);
    const firstMap = map.hook.result.current;
    act(() => map.store.setState({ value: new Map([["a", 1]]) }));
    expect(map.hook.result.current).not.toBe(firstMap);

    const keyed = derived({ a: 1 }, (v) => ({ ...(v as object) }));
    const firstKeyed = keyed.hook.result.current;
    act(() => keyed.store.setState({ value: { b: 1 } }));
    expect(keyed.hook.result.current).not.toBe(firstKeyed);
    expect(keyed.hook.result.current).toEqual({ b: 1 });
  });
});
