import type { listen as TauriListen, UnlistenFn } from "@tauri-apps/api/event";

export type NativeListen = typeof TauriListen;
export type NativeUnlisten = UnlistenFn;

/** Loads Tauri's event listener without subscribing yet. */
export const loadNativeListen = (): Promise<NativeListen> =>
  import("@tauri-apps/api/event").then((module) => module.listen);

export async function listenNative<T>(
  event: string,
  handler: (event: { payload: T }) => void,
  options?: Parameters<NativeListen>[2],
): Promise<() => void> {
  const listen = await loadNativeListen();
  return options
    ? listen<T>(event, handler, options)
    : listen<T>(event, handler);
}
