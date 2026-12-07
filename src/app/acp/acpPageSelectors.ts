import { useMemo, useRef } from "react";
import { useStore } from "zustand";
import type {
  AcpChatPage,
  AgentSessionProjection,
} from "../../domain/acp/acpProjection";
import { acpProjectionStoreFor } from "./acpProjectionRegistry";

/**
 * Narrow reads over one Chat's projection page (PF-16).
 *
 * A streaming projection delta (`applyDeltaToPage`) replaces only `turns` and
 * `projectionRevision`; every other page field keeps its identity. A component
 * that does not render turns subscribes to one of these selectors instead of
 * the whole `page`, so a streamed token does not re-render it.
 */

function sameFields(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (
    !a ||
    !b ||
    typeof a !== "object" ||
    typeof b !== "object" ||
    Object.getPrototypeOf(a) !== Object.getPrototypeOf(b) ||
    a instanceof Map ||
    a instanceof Set
  )
    return false;
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every(
      (key) =>
        Object.hasOwn(b, key) &&
        Object.is(Reflect.get(a, key), Reflect.get(b, key)),
    )
  );
}

/**
 * zustand's `useShallow` for the plain objects and arrays page reads derive:
 * a fresh result equal field by field keeps the previous reference. (Maps and
 * Sets compare by identity.) Kept local so the Agent chat does not ship
 * zustand's iterable-aware shallow compare.
 */
export function useShallowRead<S, T>(select: (state: S) => T) {
  const previous = useRef<T>(undefined);
  return (state: S): T => {
    const next = select(state);
    return sameFields(previous.current, next)
      ? (previous.current as T)
      : (previous.current = next);
  };
}

/** The page without its streamed fields: identity, sessions and surfaces. */
export type AcpPageHead = Omit<AcpChatPage, "turns" | "projectionRevision">;

function acpPageHead(page: AcpChatPage | null): AcpPageHead | null {
  if (!page) return null;
  const { turns: _turns, projectionRevision: _revision, ...head } = page;
  return head;
}

export function currentAcpSession(
  page: Pick<AcpChatPage, "sessions" | "currentSessionId"> | null | undefined,
): AgentSessionProjection | undefined {
  return page?.sessions.find((session) => session.id === page.currentSessionId);
}

/**
 * The page head, shallow-compared field by field: a delta that only moves
 * turns or the projection revision leaves the returned head unchanged.
 */
export function useAcpPageHead(
  chatId: string | null | undefined,
): AcpPageHead | null {
  return useStore(
    acpProjectionStoreFor(chatId ?? null),
    useShallowRead((state) => acpPageHead(state.page)),
  );
}

/** The current session's projection, or undefined before one is bound. */
export function useAcpCurrentSession(
  chatId: string | null | undefined,
): AgentSessionProjection | undefined {
  return useStore(acpProjectionStoreFor(chatId ?? null), (state) =>
    currentAcpSession(state.page),
  );
}

/**
 * Any primitive or identity-stable value derived from the page. The selector
 * must return a primitive or an existing page reference, never a fresh object.
 */
export function useAcpPageSelect<T>(
  chatId: string | null | undefined,
  select: (page: AcpChatPage | null) => T,
): T {
  return useStore(acpProjectionStoreFor(chatId ?? null), (state) =>
    select(state.page),
  );
}

/**
 * A derived object compared field by field: re-renders only when one of the
 * derived fields changes, even if the selector builds a fresh object.
 */
export function useAcpPageShallow<T extends object | null>(
  chatId: string | null | undefined,
  select: (page: AcpChatPage | null) => T,
): T {
  return useStore(
    acpProjectionStoreFor(chatId ?? null),
    useShallowRead((state) => select(state.page)),
  );
}

// Streamed prose changes revision per token; its id and lifecycle are its
// structure. Every other item kind keys on its revision.
const STREAMED_PROSE: ReadonlySet<string> = new Set(["text", "thoughtSummary"]);

/**
 * A primitive key over the page's turn structure: turns, their state and
 * counts, and each item's id and revision, with streamed prose keyed on its
 * lifecycle instead. A token appended to a streaming reply leaves it unchanged.
 */
function acpPageStructureKey(page: AcpChatPage | null): string | null {
  if (!page) return null;
  let key = "";
  for (const turn of page.turns) {
    key += `${turn.id}|${turn.state}|${turn.activities?.length ?? 0}|${turn.browserOperations?.length ?? 0}|`;
    for (const item of turn.items) {
      key += `${item.id}:${STREAMED_PROSE.has(item.kind) ? item.lifecycle : item.revision};`;
    }
    key += "\n";
  }
  return key;
}

/**
 * The page for readers that derive structure from turns (task resources,
 * subagent tabs, file-change stats) but never render streamed prose. It
 * refreshes when the page head or turn structure changes, not per token.
 * Transcript renderers subscribe to the live page instead.
 */
export function useAcpStructuralPage(
  chatId: string | null | undefined,
): AcpChatPage | null {
  const store = acpProjectionStoreFor(chatId ?? null);
  const head = useAcpPageHead(chatId);
  const structure = useStore(store, (state) => acpPageStructureKey(state.page));
  // eslint-disable-next-line react-hooks/exhaustive-deps -- head and structure key the snapshot
  return useMemo(() => store.getState().page, [store, head, structure]);
}
