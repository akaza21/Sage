import { vi } from "vitest";

export type NativeEventHandler = (event: { payload: unknown }) => void;

export function installTauriInternals(
  value: Record<string, unknown> = {},
): void {
  Object.defineProperty(window, "__TAURI_INTERNALS__", {
    configurable: true,
    writable: true,
    value,
  });
}

export function clearTauriInternals(): void {
  Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
  Reflect.deleteProperty(window, "__TAURI_EVENT_PLUGIN_INTERNALS__");
}

export function createTauriCallbackBridge(
  invokeImpl?: (
    cmd: string,
    args?: Record<string, unknown>,
  ) => unknown | Promise<unknown>,
) {
  const callbacks = new Map<number, (event: unknown) => void>();
  const eventHandlers = new Map<string, Set<number>>();
  let nextId = 0;
  const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === "plugin:event|listen") {
      const name = String(args?.event ?? "");
      const id = Number(args?.handler ?? 0);
      let set = eventHandlers.get(name);
      if (!set) {
        set = new Set();
        eventHandlers.set(name, set);
      }
      set.add(id);
      return id;
    }
    if (cmd === "plugin:event|unlisten") {
      const name = String(args?.event ?? "");
      const id = Number(args?.eventId ?? 0);
      eventHandlers.get(name)?.delete(id);
      callbacks.delete(id);
      return null;
    }
    return invokeImpl ? invokeImpl(cmd, args) : undefined;
  });
  const install = () => {
    Object.defineProperty(window, "__TAURI_EVENT_PLUGIN_INTERNALS__", {
      configurable: true,
      writable: true,
      value: {
        unregisterListener: (_event: string, id: number) => {
          callbacks.delete(id);
        },
      },
    });
    installTauriInternals({
      metadata: { currentWindow: { label: "main" } },
      transformCallback: (callback: (event: unknown) => void) => {
        const id = ++nextId;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback: (id: number) => {
        callbacks.delete(id);
      },
      invoke,
    });
  };
  install();
  return {
    callbacks,
    eventHandlers,
    invoke,
    install,
    emit(id: number, event: unknown) {
      callbacks.get(id)?.(event);
    },
    emitEvent(name: string, payload: unknown) {
      for (const id of eventHandlers.get(name) ?? []) {
        callbacks.get(id)?.({ payload });
      }
    },
    reset() {
      callbacks.clear();
      eventHandlers.clear();
      nextId = 0;
      invoke.mockClear();
    },
  };
}

export function createNativeEventMock() {
  const listeners = new Map<string, Set<NativeEventHandler>>();
  const unlisten = vi.fn();
  const listen = vi.fn(async (event: string, handler: NativeEventHandler) => {
    let set = listeners.get(event);
    if (!set) {
      set = new Set();
      listeners.set(event, set);
    }
    set.add(handler);
    return () => {
      set.delete(handler);
      unlisten();
    };
  });
  return {
    listen,
    listeners,
    unlisten,
    emit(event: string, payload: unknown) {
      for (const handler of listeners.get(event) ?? []) {
        handler({ payload });
      }
    },
    reset() {
      listeners.clear();
      listen.mockClear();
      unlisten.mockClear();
    },
  };
}

export function createNativeInvokeMock(
  defaultImpl?: (...args: never[]) => unknown,
  options?: { runtime?: boolean },
) {
  const invokeNative = defaultImpl
    ? vi.fn(defaultImpl as (...args: unknown[]) => unknown)
    : vi.fn();
  let runtime = options?.runtime ?? true;
  const isTauriRuntime = vi.fn(() => runtime);
  return {
    isTauriRuntime,
    invokeNative,
    setRuntime(value: boolean) {
      runtime = value;
    },
  };
}
