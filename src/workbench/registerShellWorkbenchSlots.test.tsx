import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import {
  resetWorkbenchSlotsForTest,
  WorkbenchBrowserMenuPinControl,
} from "../shared/state/workbenchSlots";
import { registerAgentWorkbenchSlots } from "./registerAgentWorkbenchSlots";
import { registerShellWorkbenchSlots } from "./registerShellWorkbenchSlots";

afterEach(() => {
  registerShellWorkbenchSlots();
  registerAgentWorkbenchSlots();
});

it("enables Pin to Spaces on Editor cold start via shell slot registration alone", async () => {
  resetWorkbenchSlotsForTest();
  registerShellWorkbenchSlots();
  const onRun = vi.fn();

  render(
    <WorkbenchBrowserMenuPinControl
      tab={{
        id: "browser-1",
        title: "Docs",
        browserUrl: "https://example.com",
      }}
      page={{ url: "https://example.com" }}
      navigation={{ title: "Docs" }}
      menuOpen
      onRun={onRun}
    />,
  );

  await waitFor(
    () => {
      const item = screen.getByRole("menuitem", { name: "Pin to Spaces" });
      expect(item).not.toBeDisabled();
    },
    { timeout: 5000 },
  );
  fireEvent.click(screen.getByRole("menuitem", { name: "Pin to Spaces" }));
  expect(onRun).toHaveBeenCalledTimes(1);
});
