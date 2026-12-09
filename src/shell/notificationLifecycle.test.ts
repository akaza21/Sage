import { describe, expect, it, vi } from "vitest";
import type {
  NotificationChat,
  NotificationPort,
} from "../ports/nativeNotificationPort";
import {
  createNotificationVisibilityCoordinator,
  listenNotificationNavigation,
} from "./notificationLifecycle";

function observeNotificationVisibility(
  port: NotificationPort,
  chatIds: readonly string[],
  visible: boolean,
  doc: Pick<
    Document,
    "visibilityState" | "addEventListener" | "removeEventListener"
  > = document,
) {
  const sync = createNotificationVisibilityCoordinator(port, doc);
  sync("single", visible ? chatIds : null);
  return () => sync("single");
}

function port(): NotificationPort {
  return {
    getPreference: vi.fn(async () => "off" as const),
    setPreference: vi.fn(async (value) => value),
    beginVisibility: vi.fn(async () => 1),
    reportVisibility: vi.fn(async () => {}),
    takeChat: vi.fn(async () => null),
    listenOpen: vi.fn(async () => () => {}),
  };
}
const flush = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};
function source() {
  const events = new EventTarget();
  return Object.assign(events, {
    visibilityState: "visible" as DocumentVisibilityState,
  });
}

describe("notification visibility", () => {
  it("reports both displayed panes, document changes and cleanup, without polling or duplicate reports", async () => {
    const native = port();
    const document = source();
    const stop = observeNotificationVisibility(
      native,
      ["left", "right"],
      true,
      document,
    );
    await flush();
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 1,
      documentVisible: true,
      chatIds: ["left", "right"],
    });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(native.reportVisibility).toHaveBeenCalledTimes(1);
    document.visibilityState = "hidden";
    document.dispatchEvent(new Event("visibilitychange"));
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 2,
      documentVisible: false,
      chatIds: [],
    });
    document.visibilityState = "visible";
    document.dispatchEvent(new Event("visibilitychange"));
    stop();
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 4,
      documentVisible: false,
      chatIds: [],
    });
    document.dispatchEvent(new Event("visibilitychange"));
    expect(native.reportVisibility).toHaveBeenCalledTimes(4);
  });

  it("never reports a hidden Agent or a disposed renderer as visible", async () => {
    const native = port();
    let begin!: (generation: number) => void;
    vi.mocked(native.beginVisibility).mockReturnValue(
      new Promise((resolve) => {
        begin = resolve;
      }),
    );
    const stop = observeNotificationVisibility(
      native,
      ["chat"],
      true,
      source(),
    );
    stop();
    begin(4);
    await flush();
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 4,
      revision: 1,
      documentVisible: false,
      chatIds: [],
    });
    vi.mocked(native.beginVisibility).mockResolvedValue(5);
    const stopHidden = observeNotificationVisibility(
      native,
      ["chat"],
      false,
      source(),
    );
    await flush();
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 5,
      revision: 1,
      documentVisible: false,
      chatIds: [],
    });
    stopHidden();
  });

  it("reports an empty displayed set for the visible Home draft", async () => {
    const native = port();
    const stop = observeNotificationVisibility(native, [], true, source());
    await flush();
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 1,
      documentVisible: true,
      chatIds: [],
    });
    stop();
  });

  it("contains native failure and rejects neither cleanup nor visibility events", async () => {
    const native = port();
    vi.mocked(native.reportVisibility).mockRejectedValue(
      new Error("stale renderer"),
    );
    const stop = observeNotificationVisibility(
      native,
      ["chat"],
      true,
      source(),
    );
    await flush();
    stop();
    await flush();
    expect(native.reportVisibility).toHaveBeenCalledTimes(2);
  });

  it("coordinates Agent panes and Editor chat popover on one generation without dropping popover visibility", async () => {
    const native = port();
    const document = source();
    const sync = createNotificationVisibilityCoordinator(native, document);

    sync("agent-panes", ["chat-a"]);
    await flush();
    expect(native.beginVisibility).toHaveBeenCalledTimes(1);
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 1,
      documentVisible: true,
      chatIds: ["chat-a"],
    });

    // Entering Editor mode hides AgentChatPanes while EditorChatPopover shows chat-a.
    sync("agent-panes", null);
    sync("editor-popover", ["chat-a"]);
    expect(native.beginVisibility).toHaveBeenCalledTimes(1);
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 3,
      documentVisible: true,
      chatIds: ["chat-a"],
    });

    // Minimizing the Editor popover to a pill clears visible chats.
    sync("editor-popover", null);
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 4,
      documentVisible: false,
      chatIds: [],
    });

    // Reopening the popover reports chat-a again, and hiding the OS window suppresses it.
    sync("editor-popover", ["chat-a"]);
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 5,
      documentVisible: true,
      chatIds: ["chat-a"],
    });
    document.visibilityState = "hidden";
    document.dispatchEvent(new Event("visibilitychange"));
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 6,
      documentVisible: false,
      chatIds: [],
    });
    document.visibilityState = "visible";
    document.dispatchEvent(new Event("visibilitychange"));
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 7,
      documentVisible: true,
      chatIds: ["chat-a"],
    });

    // Returning to Agent split with parent + side chat reports both on the same generation.
    sync("editor-popover");
    sync("agent-panes", ["parent-chat", "side-chat"]);
    expect(native.beginVisibility).toHaveBeenCalledTimes(1);
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 9,
      documentVisible: true,
      chatIds: ["parent-chat", "side-chat"],
    });

    sync("agent-panes");
    expect(native.reportVisibility).toHaveBeenLastCalledWith({
      generation: 1,
      revision: 10,
      documentVisible: false,
      chatIds: [],
    });
  });
});

describe("notification navigation", () => {
  it("registers before draining a retained click and opens the exact native chat", async () => {
    const native = port();
    const target = { projectId: "project", chatId: "chat" };
    vi.mocked(native.takeChat).mockResolvedValueOnce(target);
    const open = vi.fn(async () => {});
    const errors = vi.fn();
    const stop = vi.fn();
    vi.mocked(native.listenOpen).mockResolvedValue(stop);
    const navigation = listenNotificationNavigation(native, open, errors);
    expect(native.takeChat).not.toHaveBeenCalled();
    await flush();
    expect(open).toHaveBeenCalledWith(target);
    expect(errors).not.toHaveBeenCalled();
    navigation.dispose();
    expect(stop).toHaveBeenCalledOnce();
  });

  it("coalesces clicks while opening", async () => {
    const native = port();
    let click!: () => void;
    vi.mocked(native.listenOpen).mockImplementation(async (wake) => {
      click = wake;
      return () => {};
    });
    let finish!: () => void;
    const open = vi.fn(
      (_chat: NotificationChat) =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    vi.mocked(native.takeChat).mockResolvedValueOnce({
      projectId: "p",
      chatId: "c",
    });
    const navigation = listenNotificationNavigation(native, open, vi.fn());
    await flush();
    for (let i = 0; i < 100; i++) click();
    expect(native.takeChat).toHaveBeenCalledTimes(1);
    finish();
    await flush();
    expect(native.takeChat).toHaveBeenCalledTimes(2);
    expect(open).toHaveBeenCalledOnce();
    navigation.dispose();
  });

  it("cleans up a late subscription and contains unavailable or deleted chat failures", async () => {
    const native = port();
    let listen!: (stop: () => void) => void;
    vi.mocked(native.listenOpen).mockReturnValue(
      new Promise((resolve) => {
        listen = resolve;
      }),
    );
    const error = vi.fn();
    const open = vi.fn(async () => {});
    const navigation = listenNotificationNavigation(native, open, error);
    navigation.dispose();
    const stop = vi.fn();
    listen(stop);
    await flush();
    expect(stop).toHaveBeenCalledOnce();
    expect(open).not.toHaveBeenCalled();
    const second = port();
    vi.mocked(second.takeChat).mockRejectedValue(new Error("unavailable"));
    const next = listenNotificationNavigation(second, open, error);
    await flush();
    expect(error).toHaveBeenCalledOnce();
    next.dispose();
  });
});
