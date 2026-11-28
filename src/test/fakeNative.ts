/**
 * The one fake allowed in Vitest: the Tauri IPC transport under
 * `invokeNative` and `listen`. App code keeps running through the real
 * ports and services; only the native side of the bridge is scripted.
 *
 * Tests register a handler per real command name (validated against the
 * `generate_handler!` list in `src-tauri/src/ipc_commands.rs`), assert on
 * what crossed the boundary (`calls`), and push backend events to `listen`
 * subscribers with `emit`.
 */
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
// Loaded up front (with the core module it imports) so the app's lazy
// `import()` resolves at once and a call cannot reach the next test's
// handlers after its own test ended.
import "@tauri-apps/api/event";
import { afterEach, beforeEach, onTestFinished } from "vitest";

import ipcCommandsSource from "../../src-tauri/src/ipc_commands.rs?raw";
import { parseCommandList } from "./nativeCommandList";

type Args = Record<string, unknown>;
type Handler = (args: Args) => unknown;
export type NativeCall = { command: string; args: Args };

/** Every command the main webview can invoke, from the real handler list. */
export const nativeCommands: ReadonlySet<string> = new Set(
  parseCommandList(ipcCommandsSource),
);

/** The installation whose test is running; earlier ones are dead. */
let liveGeneration = 0;

type Internals = {
  runCallback: (id: number, data: unknown) => void;
};

export interface FakeNative {
  /** Answer `command` with `handler`; a throw or rejection reaches the caller as the native error. */
  handle<R = unknown>(
    command: string,
    handler: (args: Args) => R | Promise<R>,
  ): void;
  /** Every invoke that crossed the boundary, in order (event plumbing excluded). */
  readonly calls: readonly NativeCall[];
  /** The `args` of each call to `command`, in order. */
  argsOf(command: string): Args[];
  /** Deliver a backend event to current `listen` subscribers. */
  emit(event: string, payload: unknown): void;
  /** Number of live `listen` subscriptions for `event`. */
  listeners(event: string): number;
  /**
   * Hold the next `count` `listen` registrations (all, by default) until
   * the returned release runs. `afterRegistered` runs as each held listener
   * registers, before the app learns of it: an event emitted there is one
   * Rust sent to a listener its owner may already have given up.
   */
  holdListen(count?: number): (afterRegistered?: () => void) => void;
}

function assertCommand(command: string) {
  if (!nativeCommands.has(command))
    throw new Error(
      `fakeNative: "${command}" is not a native command (src-tauri/src/ipc_commands.rs)`,
    );
}

function install(): FakeNative & { reset(): void } {
  const generation = ++liveGeneration;
  let ended = false;
  const alive = () => !ended && liveGeneration === generation;
  const assertAlive = () => {
    if (!alive()) throw new Error("fakeNative: used after its test ended");
  };
  // A reply settles only while its installation lives. Work released after
  // the test ended (a deferred reply, a held listener) never resumes, so its
  // continuation cannot call or unlisten through a later test's bridge.
  const reply = (produce: () => unknown) =>
    new Promise((resolve, reject) => {
      Promise.resolve()
        .then(produce)
        .then(
          (value) => alive() && resolve(value),
          (error: unknown) => alive() && reject(error),
        );
    });
  const handlers = new Map<string, Handler>();
  const calls: NativeCall[] = [];
  const subscriptions = new Map<string, Set<number>>();
  type Hold = {
    released: Promise<(() => void) | undefined>;
    remaining: number;
  };
  let listenHold: Hold | null = null;

  mockWindows("main");
  mockIPC((command, payload) => {
    const args = (payload ?? {}) as Args;
    switch (command) {
      case "plugin:event|listen": {
        const event = String(args.event);
        const id = args.handler as number;
        const register = () => {
          assertAlive();
          subscriptions.set(
            event,
            (subscriptions.get(event) ?? new Set()).add(id),
          );
          return id;
        };
        const hold = listenHold;
        if (!hold) return register();
        if (--hold.remaining === 0) listenHold = null;
        return reply(() =>
          hold.released.then((afterRegistered) => {
            const registered = register();
            afterRegistered?.();
            return registered;
          }),
        );
      }
      case "plugin:event|unlisten":
        subscriptions.get(String(args.event))?.delete(args.eventId as number);
        return null;
    }
    calls.push({ command, args });
    const handler = handlers.get(command);
    if (!handler)
      return Promise.reject(
        new Error(`fakeNative: no handler registered for "${command}"`),
      );
    return reply(() => handler(args));
  });

  return {
    handle(command, handler) {
      assertAlive();
      assertCommand(command);
      handlers.set(command, handler as Handler);
    },
    calls,
    argsOf(command) {
      assertCommand(command);
      return calls
        .filter((call) => call.command === command)
        .map((c) => c.args);
    },
    emit(event, payload) {
      assertAlive();
      const internals = (
        window as unknown as { __TAURI_INTERNALS__: Internals }
      ).__TAURI_INTERNALS__;
      for (const id of [...(subscriptions.get(event) ?? [])])
        internals.runCallback(id, { event, id, payload });
    },
    listeners(event) {
      return subscriptions.get(event)?.size ?? 0;
    },
    holdListen(count = Infinity) {
      assertAlive();
      let release!: (afterRegistered?: () => void) => void;
      const hold: Hold = {
        released: new Promise((resolve) => {
          release = resolve;
        }),
        remaining: count,
      };
      listenHold = hold;
      return (afterRegistered) => {
        if (listenHold === hold) listenHold = null;
        release(afterRegistered);
      };
    },
    reset() {
      ended = true;
      handlers.clear();
      calls.length = 0;
      subscriptions.clear();
      clearMocks();
      // clearMocks leaves the internals object, which `isTauriRuntime` reads.
      Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
      Reflect.deleteProperty(window, "__TAURI_EVENT_PLUGIN_INTERNALS__");
    },
  };
}

/**
 * Let listeners that finish registering during unmount release themselves
 * through the fake before it is removed.
 */
const settleTeardown = () => new Promise((resolve) => setTimeout(resolve, 0));

/**
 * A native reply the test settles later. Create it before the app calls:
 * `invokeNative` reaches the handler only after an async import, so a
 * resolver captured inside the handler may not exist yet.
 */
export function deferred<T = unknown>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((settle, fail) => {
    resolve = settle;
    reject = fail;
  });
  return { promise, resolve, reject };
}

/**
 * Install the fake native side for the calling test only, for files whose
 * other tests run outside the desktop app.
 */
export function fakeNativeForTest(): FakeNative {
  const fake = install();
  onTestFinished(async () => {
    await settleTeardown();
    fake.reset();
  });
  return fake;
}

/**
 * Install the fake native side before each test of the calling file (or
 * `describe`) and tear it down after. The returned object is stable; its
 * handlers, calls and subscriptions are fresh for every test.
 */
export function fakeNativeEachTest(): FakeNative {
  let current: ReturnType<typeof install> | null = null;
  beforeEach(() => {
    current = install();
  });
  afterEach(async () => {
    await settleTeardown();
    current?.reset();
    current = null;
  });
  const live = () => {
    if (!current) throw new Error("fakeNative: used outside a test");
    return current;
  };
  return {
    handle: (command, handler) => live().handle(command, handler),
    get calls() {
      return live().calls;
    },
    argsOf: (command) => live().argsOf(command),
    emit: (event, payload) => live().emit(event, payload),
    listeners: (event) => live().listeners(event),
    holdListen: (count) => live().holdListen(count),
  };
}
