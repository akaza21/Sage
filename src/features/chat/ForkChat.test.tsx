import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  onTestFinished,
  vi,
} from "vitest";

import { resetBrowserDesktopForTests } from "../../../tests/ui/simulator/browserDesktop";
import {
  browserRef,
  browserSnapshot,
} from "../../../tests/ui/simulator/browserWorkspaceFixture";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage } from "../../domain/acp";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { deferred, fakeNativeEachTest } from "../../test/fakeNative";
import { nativeChatPage } from "../../test/nativeChatPage";
import { settleLazyModules } from "../../test/settleLazyModules";
import { page } from "./acp/acpProjection.fixture";
import { AnswerActions } from "./AnswerActions";
import { ForkChatDialog, forkChat } from "./ForkChat";
import { ForkDivider } from "./ForkHistory";
import { ForkChatDialogHost } from "./ForkChatDialogHost";
import { useInheritedStore } from "./inheritedComposerModelState";

const native = fakeNativeEachTest();
/** What Rust answers to `get_acp_chat_page`, in order. */
let parentPages: Array<unknown | Promise<unknown>> = [];

const nativePage = (
  chatId: string,
  turnIds: string[],
  nextCursor: string | null = null,
) => nativeChatPage(chatId, turnIds, { nextCursor });

/** The inherited Turns shown, by their answer text. */
async function shownAnswers(history: HTMLElement) {
  await settleLazyModules();
  return within(history)
    .getAllByText(/^Answer turn-/)
    .map((node) => node.textContent?.replace("Answer ", ""));
}

const initial = useWorkbenchStore.getState();

beforeEach(() => {
  useWorkbenchStore.setState(initial, true);
  parentPages = [];
  native.handle("get_acp_chat_page", () => {
    const next = parentPages.length > 1 ? parentPages.shift() : parentPages[0];
    if (!next) throw { kind: "rejected", message: "No such chat." };
    return next;
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  clearAcpProjectionRegistry();
  useInheritedStore.setState({}, true);
  resetBrowserDesktopForTests();
});

function forkablePage(
  overrides: { fork?: boolean; residency?: "hot" | "cold" } = {},
): AcpChatPage {
  const next = page("completed");
  return {
    ...next,
    sessions: [
      {
        id: "session-1",
        runtimeEpoch: "2",
        residency: overrides.residency ?? "hot",
        capabilities: {
          rewind: {
            effects: { conversation: false, files: false },
            targets: "latestTurn",
            forkAt: overrides.fork ?? true,
            onResume: false,
          },
        },
      },
    ] as never,
  };
}

async function renderActions(acpPage: AcpChatPage) {
  render(
    <ForkChatDialogHost focusRoot={{ current: null }}>
      <AnswerActions text="Normalized answer" page={acpPage} forkable />
    </ForkChatDialogHost>,
  );
  await settleLazyModules();
}

describe("answer More actions", () => {
  it("offers exactly one item, Branch in new chat, when the session can fork", async () => {
    await renderActions(forkablePage());
    const actions = screen.getByLabelText("Message actions");
    const buttons = within(actions).getAllByRole("button");
    expect(buttons.map((button) => button.getAttribute("aria-label"))).toEqual([
      "Copy",
      "More actions",
    ]);
    const more = within(actions).getByRole("button", { name: "More actions" });
    expect(more).toHaveAttribute("aria-haspopup", "menu");
    fireEvent.click(more);
    const menu = await screen.findByRole("menu", { name: "Answer actions" });
    const items = within(menu).getAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual([
      "Branch in new chat",
    ]);
    fireEvent.click(items[0]);
    const dialog = await screen.findByRole("dialog", {
      name: "Fork chat from here",
    });
    const options = within(dialog).getAllByRole("button");
    expect(options).toHaveLength(1);
    expect(options[0]).toHaveTextContent(
      "Fork in this workspaceFork from this message in the current workspace",
    );
    expect(within(dialog).queryByText(/worktree/i)).toBeNull();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(
      screen.queryByRole("dialog", { name: "Fork chat from here" }),
    ).toBeNull();
  });

  it.each([
    ["a pointer or scripted click", false, "true"],
    ["Enter on the menu item", true, null],
  ])(
    "pre-fills the dialog option only when Enter or Space opened it, not after %s (s2/f0055)",
    async (_, byKey, fresh) => {
      await renderActions(forkablePage());
      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      const item = await screen.findByRole("menuitem", {
        name: "Branch in new chat",
      });
      // A scripted click focuses programmatically, which can match
      // :focus-visible; only a real Enter or Space counts as keyboard.
      const matches = vi
        .spyOn(Element.prototype, "matches")
        .mockReturnValue(true);
      if (byKey) fireEvent.keyDown(item, { key: "Enter" });
      fireEvent.click(item);
      // Role queries consult Element.matches, so restore it before looking.
      matches.mockRestore();
      const option = await screen.findByRole("button", {
        name: /Fork in this workspace/,
      });
      expect(option.getAttribute("data-fresh")).toBe(fresh);
    },
  );

  it.each([
    ["the capability is false", forkablePage({ fork: false })],
    ["the runtime is parked", forkablePage({ residency: "cold" })],
    [
      "the chat is a temporary side chat",
      { ...forkablePage(), chatId: "side-1" } as AcpChatPage,
    ],
    [
      "the latest Turn did not complete",
      {
        ...forkablePage(),
        turns: [{ ...forkablePage().turns[0], state: "failed" }],
      } as AcpChatPage,
    ],
  ])(
    "still opens, offering only Copy, when %s (no action that can't be done)",
    async (_, acpPage) => {
      const writeText = vi.fn().mockResolvedValue(undefined);
      vi.stubGlobal("navigator", { clipboard: { writeText } });
      await renderActions(acpPage);
      const more = screen.getByRole("button", { name: "More actions" });
      fireEvent.click(more);
      const menu = await screen.findByRole("menu", { name: "Answer actions" });
      const items = within(menu).getAllByRole("menuitem");
      expect(items.map((item) => item.textContent)).toEqual(["Copy"]);
      await act(async () => {
        fireEvent.click(items[0]);
      });
      expect(writeText).toHaveBeenCalledWith("Normalized answer");
      expect(screen.queryByRole("menu", { name: "Answer actions" })).toBeNull();
      expect(more).toHaveFocus();
      vi.unstubAllGlobals();
    },
  );
});

describe("Fork chat from here", () => {
  it("dims while pending and closes once the fork commits", async () => {
    let finish: (reason: string | null) => void = () => {};
    const fork = vi.fn(
      () => new Promise<string | null>((resolve) => (finish = resolve)),
    );
    const onClose = vi.fn();
    render(
      <ForkChatDialog
        chatId="chat-1"
        turnId="turn-1"
        onClose={onClose}
        fork={fork}
      />,
    );
    const option = screen.getByRole("button", {
      name: /Fork in this workspace/,
    });
    expect(option).toHaveFocus();
    fireEvent.click(option);
    expect(fork).toHaveBeenCalledWith({ chatId: "chat-1", turnId: "turn-1" });
    expect(
      screen.getByRole("group", { name: "Fork chat from here" }),
    ).toHaveAttribute("aria-busy", "true");
    expect(option).toBeDisabled();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => finish(null));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("opens on the 12% scrim with its first option focused but not pre-filled (Codex s2/f0055)", () => {
    render(
      <ForkChatDialog
        chatId="chat-1"
        turnId="turn-1"
        onClose={() => {}}
        fork={async () => null}
      />,
    );
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveClass("dialog--scrim");
    const option = screen.getByRole("button", {
      name: /Fork in this workspace/,
    });
    expect(option).toHaveFocus();
    expect(option).toHaveAttribute("data-fresh", "true");
    fireEvent.keyDown(option, { key: "ArrowDown" });
    expect(option).not.toHaveAttribute("data-fresh");
  });

  it("gives the committed fork the parent's confirmed model and effort (Codex s2/f0066)", async () => {
    resetBrowserDesktopForTests();
    await useWorkbenchStore.getState().initialize();
    const parentId = browserSnapshot.activeTabId!;
    acpProjectionStoreFor(parentId).setState({
      page: {
        ...page("completed"),
        chatId: parentId,
        sessionConfig: {
          sageAgentSessionId: "parent-session",
          configOptions: [],
          confirmedModel: { id: "gpt-x", name: "GPT X" },
          confirmedEffort: "high",
        },
      } as never,
    });
    // Rust commits the fork and makes it the active Chat.
    const parent = useWorkbenchStore.getState().tabs[0]!;
    const forkTab = { ...parent, id: "fork-1", pinned: false, position: 1 };
    // The simulated desktop has no fork; stand in for Rust's reply.
    const chatPort = getWorkbenchPorts().chat;
    onTestFinished(() => {
      delete chatPort.forkChat;
    });
    chatPort.forkChat = async ({ expectedTransitionEpoch }) => ({
      committed: true,
      transitionEpoch: expectedTransitionEpoch + 1,
      snapshot: {
        ...structuredClone(browserSnapshot),
        transitionEpoch: expectedTransitionEpoch + 1,
        tabs: [parent, forkTab],
        activeTabId: "fork-1",
      },
      recoveryError: null,
    });
    await expect(
      forkChat({ chatId: parentId, turnId: "turn-1" }),
    ).resolves.toBe(null);
    expect(useWorkbenchStore.getState().activeTabId).toBe("fork-1");
    expect(useInheritedStore.getState()["fork-1"]).toEqual({
      model: "GPT X",
      effort: "High",
      id: "gpt-x",
    });
  });

  it("reports a failed fork inline and stays open for another try", async () => {
    const onClose = vi.fn();
    render(
      <ForkChatDialog
        chatId="chat-1"
        turnId="turn-1"
        onClose={onClose}
        fork={async () => "This chat is too long to fork."}
      />,
    );
    await act(async () => {
      fireEvent.click(
        screen.getByRole("button", { name: /Fork in this workspace/ }),
      );
    });
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Couldn't fork this chat. This chat is too long to fork.",
    );
    expect(onClose).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: /Fork in this workspace/ }),
    ).toBeEnabled();
  });

  it("asks the browser port for the fork and adopts its snapshot", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-1" } as never,
      tabs: [
        { id: "chat-1", kind: "chat", title: "Chat: X", position: 0 },
      ] as never,
      activeTabId: "chat-1",
      nativeTransitionEpoch: 4,
      projectTransitioning: false,
    });
    const port = vi.fn(async () => {
      throw new Error("This chat can't be forked from this answer");
    });
    getWorkbenchPorts().chat.forkChat = port;
    try {
      await expect(
        forkChat({ chatId: "chat-1", turnId: "turn-1" }),
      ).resolves.toBe("This chat can't be forked from this answer");
      expect(port).toHaveBeenCalledWith(
        expect.objectContaining({
          chatId: "chat-1",
          turnId: "turn-1",
          expectedTransitionEpoch: 4,
        }),
      );
      expect(useWorkbenchStore.getState().error).toBeNull();
      expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
    } finally {
      delete getWorkbenchPorts().chat.forkChat;
    }
  });
});

describe("Continued from chat", () => {
  it("shows the parent's history through the fork Turn, read-only, above the divider (P2)", async () => {
    parentPages = [
      nativePage("chat-parent", ["turn-a", "turn-fork", "turn-later"]),
    ];
    useWorkbenchStore.setState({
      project: { id: "project-1" } as never,
      nativeTransitionEpoch: 6,
      tabs: [{ id: "chat-parent", kind: "chat" }] as never,
    });
    render(<ForkDivider parentChatId="chat-parent" forkTurnId="turn-fork" />);
    const history = await screen.findByRole("group", {
      name: "History from the parent chat",
    });
    await settleLazyModules();
    expect(history).not.toHaveAttribute("inert");
    expect(await shownAnswers(history)).toEqual(["turn-a", "turn-fork"]);
    expect(native.argsOf("get_acp_chat_page")).toEqual([
      {
        request: expect.objectContaining({
          chatId: "chat-parent",
          projectGeneration: "6",
          cursor: null,
        }),
      },
    ]);
    const divider = screen.getByRole("button", { name: "Continued from chat" });
    expect(
      history.compareDocumentPosition(divider) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("shows no inherited history when the fork Turn is outside the parent's page", async () => {
    parentPages = [nativePage("p", ["turn-1"])];
    useWorkbenchStore.setState({ project: { id: "project-1" } as never });
    render(<ForkDivider parentChatId="p" forkTurnId="turn-gone" />);
    await waitFor(() =>
      expect(native.argsOf("get_acp_chat_page")).toHaveLength(1),
    );
    await settleLazyModules();
    expect(
      screen.queryByRole("group", { name: "History from the parent chat" }),
    ).toBeNull();
  });

  it("says when earlier history isn't shown, and keeps it through a re-fetch", async () => {
    // Rust's bounded page holds the latest 20 Turns; older ones are behind
    // its cursor.
    const turns = Array.from({ length: 20 }, (_, index) => `turn-${index + 5}`);
    const refetch = deferred();
    parentPages = [nativePage("p", turns, "older-turns"), refetch.promise];
    useWorkbenchStore.setState({
      project: { id: "project-1" } as never,
      nativeTransitionEpoch: 1,
    });
    render(<ForkDivider parentChatId="p" forkTurnId="turn-22" />);
    const history = await screen.findByRole("group", {
      name: "History from the parent chat",
    });
    const shown = await shownAnswers(history);
    expect(shown).toHaveLength(18);
    expect(shown.at(0)).toBe("turn-5");
    expect(shown.at(-1)).toBe("turn-22");
    expect(
      within(history).getByText("Earlier history isn't shown."),
    ).toBeVisible();
    act(() => useWorkbenchStore.setState({ nativeTransitionEpoch: 2 }));
    await waitFor(() =>
      expect(native.argsOf("get_acp_chat_page")).toHaveLength(2),
    );
    expect(
      screen.getByRole("group", { name: "History from the parent chat" }),
    ).toBeVisible();
    await act(async () =>
      refetch.resolve(nativePage("p", ["turn-20", "turn-21", "turn-22"])),
    );
    expect(
      await shownAnswers(
        screen.getByRole("group", { name: "History from the parent chat" }),
      ),
    ).toEqual(["turn-20", "turn-21", "turn-22"]);
    expect(screen.queryByText("Earlier history isn't shown.")).toBeNull();
  });

  it("returns to an open parent and names an archived one in plain text", async () => {
    resetBrowserDesktopForTests();
    await useWorkbenchStore.getState().initialize();
    const parentId = browserSnapshot.activeTabId!;
    await act(() => useWorkbenchStore.getState().openFile(browserRef("a.ts")));
    expect(useWorkbenchStore.getState().activeTabId).not.toBe(parentId);
    const { rerender } = render(<ForkDivider parentChatId={parentId} />);
    await act(async () => {
      fireEvent.click(
        screen.getByRole("button", { name: "Continued from chat" }),
      );
    });
    expect(useWorkbenchStore.getState().activeTabId).toBe(parentId);
    rerender(<ForkDivider parentChatId="chat-archived" />);
    expect(
      screen.queryByRole("button", { name: "Continued from chat" }),
    ).toBeNull();
    expect(
      screen.getByText("Continued from an archived chat"),
    ).toBeInTheDocument();
  });
});
