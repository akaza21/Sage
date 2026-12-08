import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { acpProjectionStoreFor } from "../../features/chat/acp/state/acpProjectionRegistry";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../domain/acp/acpProjection.fixture";
import { decodeBackgroundOutput } from "../../services/acpBackgroundTaskOutput";
import { BackgroundTaskOutput, OUTPUT_POLL_MS } from "./BackgroundTaskOutput";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../test/__tests__/tauri";

// The native IPC edge: Rust's bounded read of one task's output.
const native = vi.hoisted(() => ({
  output: "",
  reported: true,
  reads: [] as { taskId: string; cursor: number }[],
  controls: [] as unknown[],
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (
    command: string,
    args: { request: Record<string, unknown> },
  ) => {
    if (command === "control_acp_session") {
      native.controls.push(args.request);
      return { summary: "Stopped" };
    }
    if (command !== "get_background_task_output")
      throw new Error(`unexpected command ${command}`);
    const { taskId, cursor } = args.request as {
      taskId: string;
      cursor: number;
    };
    native.reads.push({ taskId, cursor });
    if (!native.reported)
      throw { kind: "unavailable", reason: "capabilityUnavailable" };
    const text = native.output.slice(cursor);
    return {
      text,
      start: cursor,
      next: native.output.length,
      dropped: 0,
      size: native.output.length,
    };
  },
}));

const TASK = "0123456789abcdef01234567";

function page(state: "running" | "completed", readable = true): AcpChatPage {
  return {
    projectId: "project-1",
    chatId: "chat-1",
    title: "Chat",
    projectionRevision: "1",
    currentSessionId: "session-a",
    sessions: [
      agentSessionFixture({
        runtimeEpoch: "3" as never,
        capabilities: capabilitySetFixture({
          backgroundTaskOutputRead: readable,
        }),
      }),
    ],
    turns: [],
    nextCursor: null,
    sessionSurface: {
      activities: [
        {
          key: TASK,
          kind: "backgroundTask",
          label: "sleep 20",
          state,
          stoppable: state === "running",
        },
      ],
    },
  } as unknown as AcpChatPage;
}

beforeEach(() => {
  vi.useFakeTimers();
  installTauriInternals();
  native.output = "";
  native.reported = true;
  native.reads = [];
  native.controls = [];
});

afterEach(() => {
  vi.useRealTimers();
  clearTauriInternals();
  acpProjectionStoreFor("chat-1").setState({ page: null });
});

const tick = () => act(() => vi.advanceTimersByTimeAsync(OUTPUT_POLL_MS));

it("streams a running task's output from a cursor and stops once it ends", async () => {
  acpProjectionStoreFor("chat-1").setState({ page: page("running") });
  native.output = "starting\n";
  render(<BackgroundTaskOutput chatId="chat-1" taskId={TASK} />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(screen.getByLabelText("Task output")).toHaveTextContent("starting");

  native.output = "starting\ndone\n";
  await tick();
  expect(screen.getByLabelText("Task output").textContent).toBe(
    "starting\ndone\n",
  );
  expect(native.reads.map(({ cursor }) => cursor)).toEqual([0, 9]);

  await act(async () => {
    acpProjectionStoreFor("chat-1").setState({ page: page("completed") });
  });
  await tick();
  const settled = native.reads.length;
  await tick();
  await tick();
  expect(native.reads.length).toBe(settled);
  expect(native.reads.every(({ taskId }) => taskId === TASK)).toBe(true);
});

it("waits for a Claude Code task's file while it runs", async () => {
  native.reported = false;
  acpProjectionStoreFor("chat-1").setState({ page: page("running") });
  render(<BackgroundTaskOutput chatId="chat-1" taskId={TASK} />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(
    screen.getByText("Output shows when the task finishes."),
  ).toBeInTheDocument();

  native.reported = true;
  native.output = "done\n";
  await act(async () => {
    acpProjectionStoreFor("chat-1").setState({ page: page("completed") });
  });
  await tick();
  expect(screen.getByLabelText("Task output")).toHaveTextContent("done");
});

it("reads nothing for a harness without the output read", async () => {
  acpProjectionStoreFor("chat-1").setState({ page: page("running", false) });
  render(<BackgroundTaskOutput chatId="chat-1" taskId={TASK} />);
  await tick();
  expect(native.reads).toEqual([]);
  expect(
    screen.getByText("Not available for this harness yet."),
  ).toBeInTheDocument();
});

it("refuses a read whose cursor runs past its bounded size", () => {
  expect(
    decodeBackgroundOutput({
      text: "a",
      start: 0,
      next: 1,
      dropped: 0,
      size: 1,
    }),
  ).toEqual({ text: "a", start: 0, next: 1, dropped: 0, size: 1 });
  expect(
    decodeBackgroundOutput({
      text: "a",
      start: 2,
      next: 1,
      dropped: 0,
      size: 1,
    }),
  ).toBeNull();
  expect(
    decodeBackgroundOutput({
      text: "a",
      start: 0,
      next: 5,
      dropped: 0,
      size: 1,
    }),
  ).toBeNull();
});

it("renders header metadata, copies output, and stops a running stoppable task", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.assign(navigator, { clipboard: { writeText } });
  acpProjectionStoreFor("chat-1").setState({ page: page("running") });
  native.output = "line 1\n";
  render(<BackgroundTaskOutput chatId="chat-1" taskId={TASK} />);
  await act(() => vi.advanceTimersByTimeAsync(0));

  expect(screen.getByRole("heading", { name: "sleep 20" })).toBeVisible();
  expect(screen.getByText("Running")).toBeVisible();

  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Copy output" }));
  });
  expect(writeText).toHaveBeenCalledWith("line 1\n");
  expect(screen.getByRole("button", { name: "Copy output" })).toHaveTextContent(
    "Copied",
  );

  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  });
  expect(native.controls).toHaveLength(1);

  await act(async () => {
    acpProjectionStoreFor("chat-1").setState({ page: page("completed") });
  });
  expect(screen.getByText("Done")).toBeVisible();
  expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
});

it("cancels the Copied timer cleanly when unmounted before it fires", async () => {
  const clearSpy = vi.spyOn(globalThis, "clearTimeout");
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.assign(navigator, { clipboard: { writeText } });
  acpProjectionStoreFor("chat-1").setState({ page: page("completed") });
  native.output = "hello\n";
  const { unmount } = render(
    <BackgroundTaskOutput chatId="chat-1" taskId={TASK} />,
  );
  await act(() => vi.advanceTimersByTimeAsync(0));

  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Copy output" }));
  });
  expect(screen.getByRole("button", { name: "Copy output" })).toHaveTextContent(
    "Copied",
  );
  clearSpy.mockClear();
  unmount();
  expect(clearSpy).toHaveBeenCalled();
  await act(() => vi.advanceTimersByTimeAsync(2_000));
});
