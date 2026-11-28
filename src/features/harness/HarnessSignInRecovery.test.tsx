import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import type { StartAcpSessionRequest } from "../../domain/acp";
import { agentSessionFixture } from "../../domain/acpProjection.fixture";
import { acpDesktop } from "../../services/acpDesktop";
import { deferred, fakeNativeEachTest } from "../../test/fakeNative";
import {
  HarnessSignInRecovery,
  HarnessAccountMenu,
} from "./HarnessSignInStatus";
import { HarnessDiscoveryNotice } from "../chat/HarnessDiscoveryNotice";
import { composerDisabledReason } from "../chat/composerDisabledReason";
import {
  refreshHarnessSignIn,
  harnessSignInStatus,
  reportHarnessSignInRequired,
  resetHarnessSignInForTest,
} from "./harnessSignIn";

let nativeTime = 100;

const native = fakeNativeEachTest();
type Request = Record<string, unknown> & { refresh?: boolean };
type Reply = (request: Request) => unknown;
/**
 * Serve `command` from Rust: queued one-shot replies first, then the
 * standing reply. Replies see the request the app sent.
 */
function serve(command: string, standing: Reply) {
  const once: Reply[] = [];
  native.handle(command, ({ request }) =>
    (once.shift() ?? standing)(request as Request),
  );
  return {
    once(reply: Reply) {
      once.push(reply);
    },
    set(reply: Reply) {
      standing = reply;
    },
  };
}
const signedIn: Reply = (request) => ({
  ...request,
  rootId: "root",
  runtimeEpoch: "1",
  account: "managedChatgpt",
  accountReadStartedAt: ++nativeTime,
  models: [{ id: "model", name: "Model", isDefault: true }],
  defaultModelId: "model",
});
const signedOut: Reply = (request) => ({
  ...request,
  rootId: "root",
  runtimeEpoch: "1",
  account: "signedOut",
  accountReadStartedAt: ++nativeTime,
  models: [],
  defaultModelId: null,
});
/** A Codex auth reply echoing the scope (Rust never echoes consent). */
const auth = (scope: Request, phase: string, revision: string) => {
  const { consent: _consent, ...rest } = scope;
  return { ...rest, phase, revision };
};
let discovery: ReturnType<typeof serve>;
const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  resetHarnessSignInForTest();
  useWorkbenchStore.setState(initial, true);
  vi.useRealTimers();
});

function install() {
  useWorkbenchStore.setState({
    project: {
      id: "project",
      name: "Project",
      roots: [
        {
          id: "root",
          name: "Root",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    harnesses: [
      {
        id: "account",
        name: "Account harness",
        description: "",
        source: "builtIn",
        installState: "available",
        transport: "acp",
        bindingId: "account-binding",
        accountModelDiscovery: true,
      },
    ],
    selectedHarnessId: "account",
    harnessDiscoveryPhase: "signInRequired",
    harnessAccount: "signedOut",
    harnessAccountReadStartedAt: ++nativeTime,
  });
  discovery = serve("get_codex_discovery", signedIn);
}

function authFailure(harnessId: string) {
  return (
    <HarnessSignInRecovery
      recovery={{
        harnessId,
        scope: "failed-turn",
        onSignedIn: () => undefined,
      }}
    />
  );
}

function sendDisabledReason() {
  return composerDisabledReason({
    actionBusy: false,
    activeTurn: false,
    availableBinding: true,
    chatLoadFailed: false,
    harnessAvailable: true,
    harnessDiscoveryPhase: useWorkbenchStore.getState().harnessDiscoveryPhase,
    projectTransitioning: false,
    selectedHarness: { name: "Codex" },
    useNativeAcp: true,
  });
}

it.each(["focus", "check"])(
  "%s requests a fresh account after external login while discovery is cached signed out",
  async (trigger) => {
    install();
    discovery.set((request) =>
      request.refresh ? signedIn(request) : signedOut(request),
    );
    // Selection can reuse a native snapshot; explicit recovery must bypass it.
    await useWorkbenchStore.getState().selectHarness("account");
    expect(sendDisabledReason()).toBe("Finish signing in before sending.");
    render(authFailure("account"));
    await act(async () => {
      if (trigger === "focus") fireEvent.focus(window);
      else await refreshHarnessSignIn("account");
    });
    expect(sendDisabledReason()).toBeNull();
    expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
  },
);

it("keeps the listed model while an account refresh is pending or fails", async () => {
  install();
  await useWorkbenchStore.getState().retryHarnessDiscovery();
  const read = deferred();
  discovery.once(() => read.promise);
  const refresh = useWorkbenchStore.getState().retryHarnessDiscovery();
  expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
  expect(useWorkbenchStore.getState().models.map((model) => model.id)).toEqual([
    "model",
  ]);
  read.reject({ kind: "internal", message: "Account read failed." });
  await refresh;
  expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe("error");
  expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
  expect(useWorkbenchStore.getState().models.map((model) => model.id)).toEqual([
    "model",
  ]);
});

it("keeps a signed-out warning after a failed focus check and recovers on the next focus", async () => {
  install();
  const failedReadAt = ++nativeTime;
  discovery.once(() =>
    Promise.reject({
      kind: "internal",
      message: "Account read failed.",
      accountReadStartedAt: failedReadAt,
    }),
  );
  render(authFailure("account"));
  expect(screen.getByText("Account harness isn't signed in")).toBeVisible();
  await act(async () => {
    fireEvent.focus(window);
  });
  expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe("error");
  expect(harnessSignInStatus("account").state).toBe("signedOut");
  expect(harnessSignInStatus("account").evidenceAt).toBe(failedReadAt);
  expect(screen.getByText("Account harness isn't signed in")).toBeVisible();
  await act(async () => {
    fireEvent.focus(window);
  });
  expect(harnessSignInStatus("account").state).toBe("signedIn");
  expect(screen.queryByText("Account harness isn't signed in")).toBeNull();
  expect(sendDisabledReason()).toBeNull();
  expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
});

it.each(["refusal", "selection"])(
  "rejects a refresh superseded by a newer %s and waits for a fresh check",
  async (superseded) => {
    install();
    useWorkbenchStore.setState((state) => ({
      harnesses: [
        ...state.harnesses,
        {
          ...state.harnesses[0],
          id: "other",
          transport: "acp",
          installState: "available",
          bindingId: "other-binding",
          accountModelDiscovery: false,
        },
      ],
    }));
    const cached = signedIn({
      projectId: "project",
      projectGeneration: String(
        useWorkbenchStore.getState().nativeTransitionEpoch,
      ),
      bindingId: "account-binding",
    }) as Request;
    const read = deferred();
    const complete = () => read.resolve(cached);
    discovery.set(() => cached);
    discovery.once(() => read.promise);
    render(authFailure("account"));
    act(() => reportHarnessSignInRequired("account", ++nativeTime));
    let pending!: Promise<unknown>;
    await act(async () => {
      pending = refreshHarnessSignIn("account");
      if (superseded === "refusal")
        reportHarnessSignInRequired("account", ++nativeTime);
      else {
        await useWorkbenchStore.getState().selectHarness("other");
        await useWorkbenchStore.getState().selectHarness("account");
      }
      complete();
      await pending;
    });
    expect(harnessSignInStatus("account").state).toBe("signedOut");
    expect(screen.getByText("Account harness isn't signed in")).toBeVisible();
    discovery.once(() => ({
      ...cached,
      accountReadStartedAt: ++nativeTime,
    }));
    await act(async () => {
      await refreshHarnessSignIn("account");
    });
    expect(harnessSignInStatus("account").state).toBe("signedIn");
    expect(screen.queryByText("Account harness isn't signed in")).toBeNull();
  },
);

it.each([1_000, 60_001])(
  "refocusing after %i ms refreshes signed-out discovery and makes sending available",
  async (elapsed) => {
    install();
    vi.useFakeTimers();
    render(authFailure("account"));
    expect(sendDisabledReason()).toBe("Finish signing in before sending.");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(elapsed);
      fireEvent.focus(window);
      fireEvent.focus(window);
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(sendDisabledReason()).toBeNull();
    expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
    expect(screen.queryByText("Account harness isn't signed in")).toBeNull();
  },
);

it("starts a session with the discovered model after refocusing beyond the TTL", async () => {
  install();
  vi.useFakeTimers();
  let catalog: string[] = [];
  discovery.set((request) => {
    catalog = ["model"];
    return signedIn(request);
  });
  native.handle("get_codex_auth", ({ request }) => {
    // Reproduce the old native observation's catalog invalidation.
    catalog = [];
    return auth(request as Request, "signedIn", "2");
  });
  native.handle("start_acp_session", (args) => {
    const request = args.request as StartAcpSessionRequest;
    if (!catalog.includes(request.modelId!))
      throw { kind: "invalidScope", message: "Model is absent from catalog." };
    const session = agentSessionFixture({
      bindingId: request.bindingId,
      modelId: request.modelId,
    });
    return {
      projection: {
        projectId: request.projectId,
        chatId: request.chatId,
        title: "Chat",
        projectionRevision: "1",
        currentSessionId: session.id,
        sessions: [session],
        turns: [],
        nextCursor: null,
      },
    };
  });
  await useWorkbenchStore.getState().retryHarnessDiscovery();
  render(authFailure("account"));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(sendDisabledReason()).toBeNull();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(60_001);
    fireEvent.focus(window);
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(sendDisabledReason()).toBeNull();
  expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
  expect(screen.queryByText("Account harness isn't signed in")).toBeNull();
  const state = useWorkbenchStore.getState();
  const started = await acpDesktop.startSession({
    projectId: state.project!.id,
    projectGeneration: String(state.nativeTransitionEpoch),
    chatId: "chat",
    expectedProjectionRevision: "0",
    clientIntentId: "start-after-refocus",
    bindingId: "account-binding",
    modelId: state.selectedModelId,
  } as StartAcpSessionRequest);
  expect(started.projection.sessions[0].modelId).toBe("model");
});

it("can cancel an unfinished browser login and successfully retry", async () => {
  install();
  let abandon!: () => void;
  const login = serve("start_codex_auth", (scope) =>
    auth(scope, "signedIn", "3"),
  );
  login.once(
    (scope) =>
      new Promise((resolve) => {
        abandon = () => resolve(auth(scope, "signedOut", "2"));
      }),
  );
  serve("cancel_codex_auth", (scope) => {
    if (scope.projectId !== "project" || scope.bindingId !== "account-binding")
      throw { kind: "rejected", message: "Foreign login" };
    abandon();
    return auth(scope, "waiting", "2");
  });
  render(
    <>
      {authFailure("account")}
      <HarnessDiscoveryNotice />
    </>,
  );
  fireEvent.click(
    await screen.findByRole("button", { name: "Sign in to Account harness" }),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
  expect(
    await screen.findByRole("button", { name: "Sign in to Account harness" }),
  ).toBeEnabled();
  expect(sendDisabledReason()).toBe("Finish signing in before sending.");
  await act(async () => {
    fireEvent.click(
      screen.getByRole("button", { name: "Sign in to Account harness" }),
    );
  });
  expect(sendDisabledReason()).toBeNull();
  expect(useWorkbenchStore.getState().selectedModelId).toBe("model");
});

it("does not restore an old chat's sign-out after signing in from another chat", async () => {
  install();
  serve("start_codex_auth", (scope) => auth(scope, "signedIn", "2"));
  const failedChat = () => (
    <HarnessSignInRecovery
      recovery={{
        harnessId: "account",
        scope: "chat-a-failed-turn",
        onSignedIn: () => undefined,
      }}
    />
  );
  const chatA = render(failedChat());
  expect(
    await screen.findByText("Account harness isn't signed in"),
  ).toBeVisible();
  chatA.unmount();
  const chatB = render(authFailure("account"));
  await act(async () => {
    fireEvent.click(
      screen.getByRole("button", { name: "Sign in to Account harness" }),
    );
  });
  expect(screen.queryByText("Account harness isn't signed in")).toBeNull();
  chatB.unmount();
  render(failedChat());
  expect(screen.queryByText("Account harness isn't signed in")).toBeNull();
  expect(sendDisabledReason()).toBeNull();
});

it.each(["project", "harness", "request"])(
  "ignores a discovery retry's sign-in after the %s scope changes",
  async (changed) => {
    install();
    const gate = deferred();
    const complete = () => gate.resolve(undefined);
    discovery.once(async (request) => {
      await gate.promise;
      return {
        ...(signedIn(request) as Request),
        models: [{ id: "stale-model", name: "Stale model", isDefault: true }],
        defaultModelId: "stale-model",
      };
    });
    const observing = refreshHarnessSignIn("account");
    if (changed === "project")
      useWorkbenchStore.setState({ nativeTransitionEpoch: 2 });
    if (changed === "harness")
      useWorkbenchStore.setState({ selectedHarnessId: null });
    if (changed === "request")
      useWorkbenchStore.setState({ harnessRequestGeneration: 2 });
    useWorkbenchStore.setState({
      harnessDiscoveryPhase: "signInRequired",
      models: [],
      selectedModelId: null,
    });
    complete();
    await observing;
    expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe(
      "signInRequired",
    );
    expect(useWorkbenchStore.getState().selectedModelId).toBeNull();
  },
);

it("can cancel the original sidebar login after selecting another harness and retry", async () => {
  install();
  useWorkbenchStore.setState((state) => ({
    harnesses: [
      ...state.harnesses,
      {
        ...state.harnesses[0],
        id: "other",
        name: "Other harness",
        transport: "acp",
        installState: "available",
        bindingId: "other-binding",
        accountModelDiscovery: false,
      },
    ],
  }));
  let abandon!: () => void;
  discovery.set(signedOut);
  const login = serve(
    "start_codex_auth",
    (scope) =>
      new Promise((resolve) => {
        abandon = () => resolve(auth(scope, "signedOut", "2"));
      }),
  );
  serve("cancel_codex_auth", (scope) => {
    if (scope.bindingId !== "account-binding")
      throw { kind: "rejected", message: "Foreign login" };
    abandon();
    return auth(scope, "waiting", "2");
  });
  render(
    <>
      {authFailure("other")}
      <HarnessAccountMenu avatar="W" />
    </>,
  );
  await act(async () => {
    await refreshHarnessSignIn("account");
  });
  fireEvent.click(
    await screen.findByRole("button", { name: "Account: sign-in needed" }),
  );
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Sign in to Account harness" }),
  );
  await screen.findByRole("menuitem", {
    name: "Cancel sign-in to Account harness",
  });
  await act(async () => {
    await useWorkbenchStore.getState().selectHarness("other");
    fireEvent.focus(window);
  });
  fireEvent.click(
    await screen.findByRole("menuitem", {
      name: "Cancel sign-in to Account harness",
    }),
  );
  expect(
    await screen.findByRole("menuitem", { name: "Sign in to Account harness" }),
  ).toBeEnabled();
  login.once((scope) => auth(scope, "signedIn", "3"));
  discovery.set(signedIn);
  await act(async () => {
    fireEvent.click(
      screen.getByRole("menuitem", { name: "Sign in to Account harness" }),
    );
  });
  expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe("ready");
  expect(screen.queryByRole("menu")).toBeNull();
});
