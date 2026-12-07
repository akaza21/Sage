import { useEffect, useSyncExternalStore } from "react";
import { isTauriRuntime } from "../../../ports/nativeInvoke";
import { setModelStarredNative, getStarredModels } from "../api/chatApi";

const EMPTY: readonly string[] = [];
const snap = () => byBinding;
const noop = () => undefined;
let byBinding: Record<string, string[]> = {};
let loaded = false;
const listeners = new Set<() => void>();
const set = (next: Record<string, string[]>) => {
  byBinding = next;
  listeners.forEach((fn) => fn());
};

const put = (bindingId: string, list: string[]) =>
  set({ ...byBinding, [bindingId]: list });

export function toggleModelStarred(bindingId: string, modelId: string): void {
  const prev = byBinding[bindingId] ?? [];
  const starred = !prev.includes(modelId);
  const rest = prev.filter((id) => id !== modelId);
  put(bindingId, starred ? [modelId, ...rest].slice(0, 50) : rest);
  if (!isTauriRuntime()) return;
  void setModelStarredNative(bindingId, modelId, starred).then(
    (s) => Array.isArray(s) && put(bindingId, s),
    noop,
  );
}

export function useAllStarredModels(): Readonly<Record<string, string[]>> {
  useEffect(() => {
    if (loaded || !isTauriRuntime()) return;
    loaded = true;
    void getStarredModels().then(
      (d) => d && typeof d === "object" && set(d),
      noop,
    );
  }, []);
  return useSyncExternalStore(
    (fn) => (listeners.add(fn), () => void listeners.delete(fn)),
    snap,
    snap,
  );
}

export function useStarredModelIds(
  bindingId: string | null | undefined,
): readonly string[] {
  const map = useAllStarredModels();
  return bindingId ? (map[bindingId] ?? EMPTY) : EMPTY;
}

export function resetStarredModelsForTest(): void {
  loaded = false;
  set({});
}
