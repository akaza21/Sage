import type { listen as TauriListen } from "@tauri-apps/api/event";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function listenNative<T>(
  event: string,
  handler: (event: { payload: T }) => void,
  options?: Parameters<typeof TauriListen>[2],
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return options
    ? listen<T>(event, handler, options)
    : listen<T>(event, handler);
}
