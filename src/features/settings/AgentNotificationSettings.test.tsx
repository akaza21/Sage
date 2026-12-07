import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { nativeNotificationPort } from "../../ports/nativeNotificationPort";
import AgentNotificationSettings from "./AgentNotificationSettings";

vi.mock("../../ports/nativeInvoke", async () => {
  const { createNativeInvokeMock } = await import("../../test/__tests__/tauri");
  return { isTauriRuntime: createNativeInvokeMock().isTauriRuntime };
});
vi.mock("../../ports/nativeNotificationPort", () => ({
  nativeNotificationPort: {
    getPreference: vi.fn(),
    setPreference: vi.fn(),
  },
}));

const port = vi.mocked(nativeNotificationPort);
const control = () =>
  screen.getByRole<HTMLSelectElement>("combobox", {
    name: "Turn notifications",
  });

beforeEach(() => {
  vi.mocked(isTauriRuntime).mockReturnValue(true);
  port.getPreference.mockResolvedValue("off");
  port.setPreference.mockImplementation(async (value) => value);
});

it("shows the saved preference and turns notices on", async () => {
  render(<AgentNotificationSettings />);
  await waitFor(() => expect(control().value).toBe("off"));
  fireEvent.change(control(), { target: { value: "backgroundTurns" } });
  await waitFor(() => expect(control().value).toBe("backgroundTurns"));
  expect(control().disabled).toBe(false);
});

it("keeps the saved preference when saving fails", async () => {
  port.setPreference.mockRejectedValue(
    new Error("notification preference could not be saved"),
  );
  render(<AgentNotificationSettings />);
  await waitFor(() => expect(control().value).toBe("off"));
  fireEvent.change(control(), { target: { value: "backgroundTurns" } });
  expect(
    await screen.findByText("notification preference could not be saved"),
  ).toBeTruthy();
  expect(control().value).toBe("off");
  const row = control().closest(".agent-settings__row")!;
  expect(row).toHaveTextContent("notification preference could not be saved");
  expect(row.querySelectorAll(".notice--warning")).toHaveLength(1);
});

it("does not offer a native preference outside the desktop app", () => {
  vi.mocked(isTauriRuntime).mockReturnValue(false);
  render(<AgentNotificationSettings />);
  expect(screen.queryByRole("combobox")).toBeNull();
});
