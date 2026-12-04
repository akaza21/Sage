import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useNavigationOverlayDismiss } from "./useNavigationOverlayDismiss";

afterEach(cleanup);

function Harness({
  open,
  onDismiss,
}: {
  open: boolean;
  onDismiss: () => void;
}) {
  useNavigationOverlayDismiss(open, onDismiss);
  return (
    <div>
      <div className="project-sidebar">
        <button type="button">Sidebar item</button>
      </div>
      <div className="menu-popover" role="menu">
        <button type="button" role="menuitem">
          Advanced
        </button>
      </div>
      <main>
        <button type="button">Chat area</button>
      </main>
    </div>
  );
}

it("keeps the narrow navigation overlay open on clicks inside portaled menus and dismisses on outside clicks", () => {
  const onDismiss = vi.fn();
  const { getByRole } = render(<Harness open onDismiss={onDismiss} />);

  fireEvent.pointerDown(getByRole("menuitem", { name: "Advanced" }));
  expect(onDismiss).not.toHaveBeenCalled();

  fireEvent.pointerDown(getByRole("button", { name: "Sidebar item" }));
  expect(onDismiss).not.toHaveBeenCalled();

  const handledEscape = new KeyboardEvent("keydown", {
    key: "Escape",
    bubbles: true,
    cancelable: true,
  });
  handledEscape.preventDefault();
  document.dispatchEvent(handledEscape);
  expect(onDismiss).not.toHaveBeenCalled();

  fireEvent.pointerDown(getByRole("button", { name: "Chat area" }));
  expect(onDismiss).toHaveBeenCalledTimes(1);
});
