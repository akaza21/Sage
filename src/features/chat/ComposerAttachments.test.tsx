import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AgentDiffRef } from "../../domain/agentDiff";
import { diffLineCommentContext } from "../../domain/attachedContext";
import { ComposerAttachments } from "./ComposerAttachments";

const ref = {
  projectId: "project-a",
  chatId: "chat-a",
  sessionId: "session-a",
  runtimeEpoch: "1",
  turnId: "turn-a",
  itemId: "item-a",
  diffOrdinal: 0,
  snapshotRevision: "1",
  rootId: "root-a",
  relativePath: "src/app.ts",
  contentDigest: "a".repeat(64),
} as AgentDiffRef;

afterEach(cleanup);

describe("ComposerAttachments", () => {
  it("shows a removable page chip with its source URL available for review", () => {
    const page = {
      kind: "browserPage" as const,
      tabId: "browser-1",
      url: "https://example.com/article",
      title: "Example article",
      text: "Article text",
    };
    const onRemove = vi.fn();
    render(
      <ComposerAttachments
        contexts={[page]}
        disabled={false}
        onRemove={onRemove}
      />,
    );
    expect(screen.getByText("Page · Example article")).toHaveAttribute(
      "title",
      page.url,
    );
    fireEvent.click(
      screen.getByRole("button", {
        name: "Remove Page · Example article context",
      }),
    );
    expect(onRemove).toHaveBeenCalledExactlyOnceWith(page);
  });
  it.each([
    { rootId: "root-b" },
    { snapshotRevision: "2" },
    { itemId: "item-b" as AgentDiffRef["itemId"] },
  ])("preserves chip identity across immutable ref changes: %j", (identity) => {
    const first = diffLineCommentContext(ref, "new", 3, 3, "Review this");
    const second = diffLineCommentContext(
      { ...ref, ...identity },
      "new",
      3,
      3,
      "Review this",
    );
    const onRemove = vi.fn();
    const { rerender } = render(
      <ComposerAttachments
        contexts={[first, second]}
        disabled={false}
        onRemove={onRemove}
      />,
    );
    const [firstChip, secondChip] = screen.getAllByRole("listitem");
    expect(firstChip.textContent).toBe(secondChip.textContent);

    rerender(
      <ComposerAttachments
        contexts={[second, first]}
        disabled={false}
        onRemove={onRemove}
      />,
    );
    const reordered = screen.getAllByRole("listitem");
    expect(reordered[0]).toBe(secondChip);
    expect(reordered[1]).toBe(firstChip);
    fireEvent.click(within(reordered[0]).getByRole("button"));
    expect(onRemove).toHaveBeenCalledExactlyOnceWith(second);
  });

  it("renders a 56x56 thumbnail card for images and opens a modal lightbox with dimensions and remove", () => {
    const img = {
      kind: "image" as const,
      artifactId: "img-1",
      mediaType: "image/png" as const,
      width: 1280,
      height: 720,
      byteLength: 4200,
      sha256: "b".repeat(64),
      label: "mockup.png",
    };
    const onRemove = vi.fn();
    render(
      <ComposerAttachments
        contexts={[img]}
        imagePreviews={{ "img-1": "blob:mockup-preview" }}
        disabled={false}
        onRemove={onRemove}
      />,
    );

    const card = screen.getByRole("listitem");
    expect(card).toHaveClass("composer__attachment--image");
    const previewTrigger = screen.getByRole("button", {
      name: "Preview mockup.png",
    });
    expect(previewTrigger.querySelector("img")).toHaveAttribute(
      "src",
      "blob:mockup-preview",
    );
    expect(within(previewTrigger).getByText("mockup.png")).toBeVisible();

    fireEvent.click(previewTrigger);
    const dialog = screen.getByRole("dialog", { name: "mockup.png" });
    expect(dialog.querySelector("img")).toHaveAttribute(
      "src",
      "blob:mockup-preview",
    );
    expect(within(dialog).getByText("1280 × 720")).toBeVisible();

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(previewTrigger);
    const reopened = screen.getByRole("dialog", { name: "mockup.png" });
    fireEvent.click(within(reopened).getByRole("button", { name: "Remove" }));
    expect(onRemove).toHaveBeenCalledExactlyOnceWith(img);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("closes the image lightbox when clicking the backdrop or Close button", () => {
    const img = {
      kind: "image" as const,
      artifactId: "img-2",
      mediaType: "image/jpeg" as const,
      width: 0,
      height: 0,
      byteLength: 2048,
      sha256: "c".repeat(64),
      label: "photo.jpg",
    };
    render(
      <ComposerAttachments
        contexts={[img]}
        imagePreviews={{ "img-2": "blob:photo" }}
        disabled={false}
        onRemove={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Preview photo.jpg" }));
    const dialog = screen.getByRole("dialog", { name: "photo.jpg" });
    const fullImg = dialog.querySelector("img")!;
    Object.defineProperty(fullImg, "naturalWidth", { value: 800 });
    Object.defineProperty(fullImg, "naturalHeight", { value: 600 });
    fireEvent.load(fullImg);
    expect(within(dialog).getByText("800 × 600")).toBeVisible();

    fireEvent.pointerDown(dialog);
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Preview photo.jpg" }));
    fireEvent.click(
      within(screen.getByRole("dialog", { name: "photo.jpg" })).getByRole(
        "button",
        { name: "Close" },
      ),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
