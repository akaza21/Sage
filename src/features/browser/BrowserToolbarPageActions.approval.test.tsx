import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { BrowserOperationProjection } from "../../domain/browserOperation";
import type { BrowserAgentControl } from "../../ports/nativeBrowserPort";
import { fakeNativeEachTest } from "../../test/fakeNative";
import { settleLazyModules } from "../../test/settleLazyModules";
import { BrowserToolbarPageActions } from "./BrowserAttachmentControls";

const native = fakeNativeEachTest();
const CONTROL_EVENT = "browser:agent-control";
/** Rust's current approval for the tab, or a pending read to answer later. */
let control: BrowserAgentControl | null = null;
let read: Promise<BrowserAgentControl | null> | null = null;
beforeEach(() => {
  native.handle("browser_control", () => read ?? control);
  native.handle("browser_attachment_status", () => null);
});
afterEach(() => {
  cleanup();
  control = null;
  read = null;
});
const controlChanged = () => native.emit(CONTROL_EVENT, { tabId: "browser-1" });

const approved: BrowserAgentControl = {
  projectId: "project-1",
  chatId: "chat-1",
  userControl: false,
  developerMode: true,
};

function tree(
  visible: boolean,
  revision = "1",
  operation: BrowserOperationProjection | null = null,
) {
  return (
    <BrowserToolbarPageActions
      visible={visible}
      projectId="project-1"
      tabId="browser-1"
      ready
      pageRevision={revision}
      chats={[{ id: "chat-1", title: "Research chat" }]}
      operation={operation}
      attachmentEpoch={0}
      onStopped={() => undefined}
      onError={() => undefined}
    />
  );
}

it("shows a new developer grant and its revocation while the first elevated command is pending", async () => {
  control = { ...approved, developerMode: false };
  const evaluation: BrowserOperationProjection = {
    projectId: "project-1",
    chatId: "chat-1",
    sessionId: "session-1",
    turnId: "turn-1",
    tabId: "browser-1",
    operationId: "evaluation-1",
    operation: "cdp",
    phase: "started",
    origin: "https://example.com",
    summary: "Runtime.evaluate",
    createdAt: 1,
    updatedAt: 1,
  };
  const view = render(tree(true, "1", evaluation));
  // The controls read approval once their listener registers, which first
  // imports the event module: cold in this file's first test, so wait for
  // the import rather than race it against a one-second query.
  await settleLazyModules();
  await screen.findByRole("button", { name: "Take over" });
  await waitFor(() => expect(native.listeners(CONTROL_EVENT)).toBe(1));
  expect(screen.queryByText("Developer mode")).toBeNull();

  let finish!: () => void;
  const command = new Promise<void>((resolve) => {
    finish = resolve;
  }).then(() => {
    view.rerender(
      tree(true, "1", { ...evaluation, phase: "completed", updatedAt: 2 }),
    );
  });
  try {
    control = approved;
    await act(async () => {
      controlChanged();
    });
    expect(screen.getByText("Developer mode")).toBeVisible();
    expect(screen.getByRole("status")).toHaveAttribute(
      "title",
      "Agent has a browser action pending · Research chat",
    );

    control = { ...approved, developerMode: false };
    await act(async () => {
      controlChanged();
    });
    expect(screen.queryByText("Developer mode")).toBeNull();
    expect(screen.getByRole("status")).toHaveAttribute(
      "title",
      "Agent has a browser action pending · Research chat",
    );
  } finally {
    await act(async () => {
      finish();
      await command;
    });
  }
  expect(screen.getByRole("status")).toHaveAttribute(
    "title",
    "Agent attached · Research chat",
  );
});

it("refreshes approval revocation while visible and releases its subscription while hidden", async () => {
  control = approved;
  const view = render(tree(true));
  await screen.findByText("Developer mode");
  await waitFor(() => expect(native.listeners(CONTROL_EVENT)).toBe(1));
  control = { ...approved, developerMode: false };
  await act(async () => {
    controlChanged();
  });
  expect(screen.queryByText("Developer mode")).toBeNull();
  expect(screen.getByRole("status")).toHaveAttribute(
    "title",
    "Agent attached · Research chat",
  );
  view.rerender(tree(false));
  expect(view.container).toBeEmptyDOMElement();
  expect(native.listeners(CONTROL_EVENT)).toBe(0);
  control = approved;
  view.rerender(tree(true));
  await screen.findByText("Developer mode");
  await waitFor(() => expect(native.listeners(CONTROL_EVENT)).toBe(1));
  view.unmount();
  expect(native.listeners(CONTROL_EVENT)).toBe(0);
});

it("shows a grant made before listener registration completes", async () => {
  const register = native.holdListen();
  control = { ...approved, developerMode: false };
  render(tree(true));
  await act(async () => undefined);
  control = approved;
  await act(async () => register());
  expect(await screen.findByText("Developer mode")).toBeVisible();
});

it("clears a grant revoked before the waking listener finishes registering", async () => {
  control = approved;
  const view = render(tree(true));
  await screen.findByText("Developer mode");
  view.rerender(tree(false));
  const register = native.holdListen();
  view.rerender(tree(true));
  await act(async () => undefined);
  control = { ...approved, developerMode: false };
  await act(async () => register());
  await waitFor(() => expect(screen.queryByText("Developer mode")).toBeNull());
  expect(screen.getByRole("button", { name: "Take over" })).toBeVisible();
});

it("does not restore approval from a late read after a newer revocation event", async () => {
  let finish!: (control: BrowserAgentControl | null) => void;
  read = new Promise((resolve) => {
    finish = resolve;
  });
  render(tree(true));
  await act(async () => undefined);
  read = null;
  control = { ...approved, developerMode: false };
  await act(async () => {
    controlChanged();
    finish(approved);
  });
  expect(
    await screen.findByRole("button", { name: "Take over" }),
  ).toBeVisible();
  expect(screen.queryByText("Developer mode")).toBeNull();
});

it("releases a subscription that finishes registering after the controls sleep", async () => {
  const finish = native.holdListen();
  const view = render(tree(true));
  await act(async () => undefined);
  view.rerender(tree(false));
  await act(async () => finish());
  expect(native.listeners(CONTROL_EVENT)).toBe(0);
  expect(view.container).toBeEmptyDOMElement();
});

it("ignores an approval read completed during sleep and refreshes from Rust on wake", async () => {
  let finish!: (control: BrowserAgentControl | null) => void;
  read = new Promise((resolve) => {
    finish = resolve;
  });
  const view = render(tree(true));
  view.rerender(tree(false));
  await act(async () => finish(approved));
  expect(view.container).toBeEmptyDOMElement();
  read = new Promise(() => undefined);
  view.rerender(tree(true, "2"));
  expect(screen.queryByText("Developer mode")).toBeNull();
  expect(screen.queryByRole("button", { name: "Stop agent" })).toBeNull();
});
