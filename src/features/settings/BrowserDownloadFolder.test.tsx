import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

const nativeEvents = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeEventMock(),
);
const port = vi.hoisted(() => ({
  get: vi.fn(),
  choose: vi.fn(),
  reset: vi.fn(),
  get emit(): ((payload: unknown) => void) | null {
    return nativeEvents.listeners.size > 0
      ? (payload: unknown) => {
          for (const name of nativeEvents.listeners.keys()) {
            nativeEvents.emit(name, payload);
          }
        }
      : null;
  },
  unlisten: nativeEvents.unlisten,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: Parameters<typeof nativeEvents.listen>) =>
    nativeEvents.listen(...args),
}));

vi.mock("../../ports/nativeBrowserDownloadFolderPort", async (actual) => ({
  ...(await actual<Record<string, unknown>>()),
  browserDownloadFolder: () => port.get(),
  browserChooseDownloadFolder: () => port.choose(),
  browserResetDownloadFolder: () => port.reset(),
}));

import { admitDownloadFolder } from "../../ports/nativeBrowserDownloadFolderPort";
import { BrowserDownloadFolder } from "./BrowserDownloadFolder";

const FOLDER = "/downloads/remembered";

beforeEach(() => {
  nativeEvents.reset();
  port.get.mockResolvedValue({ path: null, available: false });
  port.reset.mockResolvedValue({ path: null, available: false });
});

const change = () => screen.getByRole("button", { name: "Change…" });
const reset = () => screen.getByRole("button", { name: "Reset" });

it("says the first download asks while no folder is saved", async () => {
  render(<BrowserDownloadFolder />);
  expect(
    await screen.findByText(/Not set\. The next download asks where to save/),
  ).toBeVisible();
  await waitFor(() => expect(change()).toBeEnabled());
  expect(reset()).toBeDisabled();
  expect(screen.getByText(/Programs, scripts, and shortcuts/)).toBeVisible();
});

it("changes the folder through the native picker and resets it", async () => {
  port.choose.mockResolvedValue({ path: FOLDER, available: true });
  render(<BrowserDownloadFolder />);
  await waitFor(() => expect(change()).toBeEnabled());
  fireEvent.click(change());
  expect(port.choose).toHaveBeenCalledTimes(1);
  expect(port.choose).toHaveBeenCalledWith();
  expect(await screen.findByText(FOLDER)).toHaveAttribute("title", FOLDER);
  expect(reset()).toBeEnabled();
  fireEvent.click(reset());
  expect(
    await screen.findByText(/Not set\. The next download asks/),
  ).toBeVisible();
  expect(port.reset).toHaveBeenCalledTimes(1);
  expect(reset()).toBeDisabled();
});

it("shows a saved folder that went missing and that the next download asks", async () => {
  port.get.mockResolvedValue({ path: FOLDER, available: false });
  render(<BrowserDownloadFolder />);
  expect(
    await screen.findByText(
      `${FOLDER} is missing or read-only. The next download asks where to save.`,
    ),
  ).toBeVisible();
  expect(reset()).toBeEnabled();
});

it("keeps the old folder and reports a refused change", async () => {
  port.get.mockResolvedValue({ path: FOLDER, available: true });
  port.choose.mockRejectedValue(
    "That folder can't be used for downloads. Choose a folder you can write to.",
  );
  render(<BrowserDownloadFolder />);
  await screen.findByText(FOLDER);
  fireEvent.click(change());
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "That folder can't be used for downloads.",
  );
  expect(screen.getByText(FOLDER)).toBeVisible();
});

it("reports a failed load and still lets the user choose a folder", async () => {
  port.get.mockRejectedValue(new Error("unavailable"));
  render(<BrowserDownloadFolder />);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "The download folder could not be loaded.",
  );
  await waitFor(() => expect(change()).toBeEnabled());
});

it("admits only the fields Rust sends", () => {
  expect(
    admitDownloadFolder({ path: FOLDER, available: true, revision: 4, x: 1 }),
  ).toEqual({
    path: FOLDER,
    available: true,
    revision: 4,
  });
  expect(admitDownloadFolder({ path: "", available: true })).toEqual({
    path: null,
    available: false,
    revision: 0,
  });
  expect(admitDownloadFolder(null)).toEqual({
    path: null,
    available: false,
    revision: 0,
  });
  expect(admitDownloadFolder({ path: FOLDER, available: "yes" })).toEqual({
    path: FOLDER,
    available: false,
    revision: 0,
  });
});

it("shows a folder the first download saved while Settings is open", async () => {
  const { unmount } = render(<BrowserDownloadFolder />);
  await screen.findByText(/Not set\. The next download asks/);
  await waitFor(() => expect(port.emit).not.toBeNull());
  act(() => port.emit?.({ path: FOLDER, available: true, revision: 1 }));
  expect(await screen.findByText(FOLDER)).toBeVisible();
  expect(reset()).toBeEnabled();
  unmount();
  expect(port.unlisten).toHaveBeenCalledTimes(1);
});

it("subscribes before reading, and a late snapshot never overwrites a newer event", async () => {
  let resolveSnapshot: (value: unknown) => void = () => undefined;
  port.get.mockReturnValue(
    new Promise((resolve) => {
      resolveSnapshot = resolve;
    }),
  );
  render(<BrowserDownloadFolder />);
  await waitFor(() => expect(port.get).toHaveBeenCalledTimes(1));
  expect(port.emit).not.toBeNull();
  act(() => port.emit?.({ path: FOLDER, available: true, revision: 1 }));
  expect(await screen.findByText(FOLDER)).toBeVisible();
  await act(async () => {
    resolveSnapshot({ path: null, available: false, revision: 0 });
  });
  expect(screen.getByText(FOLDER)).toBeVisible();
  await waitFor(() => expect(change()).toBeEnabled());
});

it("keeps a newly remembered folder when a canceled picker returns an older snapshot", async () => {
  let resolveChoice: (value: unknown) => void = () => undefined;
  port.get.mockResolvedValue({ path: FOLDER, available: false, revision: 1 });
  port.choose.mockReturnValue(
    new Promise((resolve) => {
      resolveChoice = resolve;
    }),
  );
  render(<BrowserDownloadFolder />);
  await waitFor(() => expect(change()).toBeEnabled());
  fireEvent.click(change());
  act(() =>
    port.emit?.({ path: "/downloads/newer", available: true, revision: 2 }),
  );
  expect(await screen.findByText("/downloads/newer")).toBeVisible();
  await act(async () => {
    resolveChoice({ path: FOLDER, available: false, revision: 1 });
  });
  expect(screen.getByText("/downloads/newer")).toBeVisible();
  await waitFor(() => expect(change()).toBeEnabled());
});

it("applies an initial snapshot committed after an earlier event", async () => {
  let resolveSnapshot: (value: unknown) => void = () => undefined;
  let readStarted: () => void = () => undefined;
  const started = new Promise<void>((resolve) => {
    readStarted = resolve;
  });
  port.get.mockImplementation(() => {
    readStarted();
    return new Promise((resolve) => {
      resolveSnapshot = resolve;
    });
  });
  render(<BrowserDownloadFolder />);
  await started;
  act(() =>
    port.emit?.({ path: "/downloads/earlier", available: true, revision: 1 }),
  );
  expect(await screen.findByText("/downloads/earlier")).toBeVisible();
  await act(async () => {
    resolveSnapshot({ path: null, available: false, revision: 2 });
  });
  expect(
    await screen.findByText(/Not set\. The next download asks/),
  ).toBeVisible();
  expect(reset()).toBeDisabled();
});

it("applies a newer Reset reply after an earlier folder-change event", async () => {
  let resolveReset: (value: unknown) => void = () => undefined;
  port.get.mockResolvedValue({ path: FOLDER, available: true, revision: 1 });
  port.reset.mockReturnValue(
    new Promise((resolve) => {
      resolveReset = resolve;
    }),
  );
  render(<BrowserDownloadFolder />);
  await screen.findByText(FOLDER);
  fireEvent.click(reset());
  act(() =>
    port.emit?.({ path: "/downloads/earlier", available: true, revision: 2 }),
  );
  expect(await screen.findByText("/downloads/earlier")).toBeVisible();
  await act(async () => {
    resolveReset({ path: null, available: false, revision: 3 });
  });
  expect(
    await screen.findByText(/Not set\. The next download asks/),
  ).toBeVisible();
  expect(reset()).toBeDisabled();
});
