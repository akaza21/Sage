import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";

import type { AcpItem } from "../../../domain/acp";
import { safeItem } from "../../../services/acpDesktopResponseItems";

import { ImageItem } from "./ImageItem";

afterEach(() => cleanup());

const png =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";

function item(dataUrl = `data:image/png;base64,${png}`, id = "image-one") {
  return {
    id,
    kind: "image",
    payload: { mediaType: "image/png", dataUrl },
  } as AcpItem as Extract<AcpItem, { kind: "image" }>;
}

describe("ImageItem", () => {
  it("keeps an unchanged thumbnail on screen across parent updates without revalidating it", () => {
    // Performance guard (2abdcf5ed): prompt attachments render ImageItem
    // outside the item memo, so an unchanged image must not re-render (and
    // re-validate its data URL) on every streamed update. Count renders of
    // the memoised function so React's own bail-out decides what counts.
    const memoised = ImageItem as unknown as {
      type: (props: object) => unknown;
    };
    const renders = vi.spyOn(memoised, "type");
    onTestFinished(() => renders.mockRestore());
    const image = item();
    const { rerender } = render(<ImageItem item={image} thumbnail />);
    rerender(<ImageItem item={image} thumbnail />);
    const thumbnail = screen.getByRole("img");
    expect(thumbnail).toBeVisible();
    expect(thumbnail).toHaveAttribute("src", image.payload.dataUrl);
    expect(renders).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Open image viewer" }));
    expect(within(screen.getByRole("dialog")).getByRole("img")).toHaveAttribute(
      "src",
      image.payload.dataUrl,
    );
  });

  it("renders a reloaded desktop image projection and resets an open viewer on remount", () => {
    const reloaded = safeItem(
      JSON.parse(
        JSON.stringify({
          id: "image-reloaded",
          projectId: "project-one",
          chatId: "chat-one",
          sessionId: "session-one",
          turnId: "turn-image",
          runtimeEpoch: "1",
          ordinal: 0,
          origin: "primary",
          activityId: null,
          lifecycle: "completed",
          revision: "0",
          createdAt: 5,
          updatedAt: 5,
          terminalAt: 5,
          toolState: null,
          kind: "image",
          payload: {
            mediaType: "image/png",
            dataUrl: `data:image/png;base64,${png}`,
            source: "agent",
          },
        }),
      ),
    );
    if (reloaded?.kind !== "image")
      throw new Error("Image projection rejected");
    const { unmount } = render(<ImageItem item={reloaded} />);
    expect(
      screen.getByRole("img", { name: "Image provided by the agent" }),
    ).toHaveAttribute("src", `data:image/png;base64,${png}`);
    fireEvent.click(screen.getByRole("button", { name: "Open image viewer" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    unmount();
    render(<ImageItem item={reloaded} />);
    expect(
      screen.getByRole("button", { name: "Open image viewer" }),
    ).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open image viewer" }));
    for (const image of screen.getAllByRole("img"))
      expect(image).toHaveAttribute("src", `data:image/png;base64,${png}`);
  });

  it("opens only the admitted data URL in an in-Sage dialog and restores focus", async () => {
    render(<ImageItem item={item()} />);
    const trigger = screen.getByRole("button", { name: "Open image viewer" });
    fireEvent.click(trigger);

    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveClass("acp-image__dialog");
    expect(
      screen.getAllByRole("img", { name: "Image provided by the agent" }),
    ).toHaveLength(2);
    expect(
      screen.getByRole("button", { name: "Close image viewer" }),
    ).toBeVisible();

    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(trigger).toHaveFocus());
  });

  it("never reopens A after direct A-open→B→A identity changes", async () => {
    const imageA = `data:image/png;base64,${png}`;
    const imageB = `data:image/png;base64,${png.replace(/.$/, "A")}`;
    const { rerender } = render(<ImageItem item={item(imageA, "image-a")} />);
    fireEvent.click(screen.getByRole("button", { name: "Open image viewer" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    rerender(<ImageItem item={item(imageB, "image-b")} />);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    rerender(<ImageItem item={item(imageA, "image-a")} />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("never reopens A after direct A-open→invalid→A identity changes", async () => {
    const imageA = `data:image/png;base64,${png}`;
    const { rerender } = render(<ImageItem item={item(imageA, "image-a")} />);
    fireEvent.click(screen.getByRole("button", { name: "Open image viewer" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    rerender(
      <ImageItem item={item("https://example.invalid/image.png", "image-b")} />,
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    rerender(<ImageItem item={item(imageA, "image-a")} />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
