import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { FileSurfaceResourceState } from "./FileSurfaceContent";
import { canPreviewBinaryImage } from "./filePreviewKind";

afterEach(cleanup);

describe("binary and image file handling", () => {
  it("identifies binary image extensions for the dedicated Image Viewer", () => {
    for (const path of [
      "src-tauri/icons/32x32.png",
      "photo.JPG",
      "banner.webp",
      "anim.gif",
      "favicon.ico",
      "hero.avif",
    ]) {
      expect(canPreviewBinaryImage(path), path).toBe(true);
    }
    for (const path of ["app-icon.svg", "src/main.rs", "README.md"]) {
      expect(canPreviewBinaryImage(path), path).toBe(false);
    }
  });

  it("shows a calm informational view instead of a blocking error for non-image binary files", () => {
    render(
      <FileSurfaceResourceState
        path="src-tauri/icons/icon.icns"
        identity="root-a:src-tauri/icons/icon.icns"
        error="invalid request: binary files cannot be opened in the editor"
      />,
    );

    expect(
      screen.getByText("src-tauri/icons/icon.icns is a binary file"),
    ).toBeVisible();
    expect(
      screen.getByText("Binary files cannot be displayed in the text editor."),
    ).toBeVisible();
    expect(screen.queryByText(/Could not open/)).toBeNull();
  });
});
