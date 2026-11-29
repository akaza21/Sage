import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { FileEditorHeader } from "./FileEditorHeader";

afterEach(cleanup);

describe("FilePathChips", () => {
  it("renders a bounded chip trail for the open editor path", () => {
    render(
      <FileEditorHeader
        lineEnding="lf"
        diskByteLen={0}
        persisting={false}
        dirty={false}
        saving={false}
        transitioning={false}
        path="src/train.py"
      />,
    );
    expect(
      screen.getByRole("navigation", { name: "File path" }),
    ).toHaveTextContent("srctrain.py");
    expect(screen.getByText("train.py")).toBeInTheDocument();
  });

  it("includes the Project name in an Agent file breadcrumb", () => {
    render(
      <FileEditorHeader
        lineEnding="lf"
        diskByteLen={0}
        persisting={false}
        dirty={false}
        saving={false}
        transitioning={false}
        path="docs/readme.md"
        projectName="Sage"
      />,
    );
    expect(
      screen.getByRole("navigation", { name: "File path" }),
    ).toHaveTextContent("Sagedocsreadme.md");
  });

  it("keeps the first directory and marks omitted middle segments", () => {
    render(
      <FileEditorHeader
        lineEnding="lf"
        diskByteLen={0}
        persisting={false}
        dirty={false}
        saving={false}
        transitioning={false}
        path="first/second/third/fourth/fifth/readme.md"
        projectName="Sage"
      />,
    );
    const breadcrumb = screen.getByRole("navigation", { name: "File path" });
    expect(breadcrumb).toHaveTextContent("Sagefirst…fourthfifthreadme.md");
    expect(breadcrumb.querySelectorAll(".file-breadcrumb__item")).toHaveLength(
      6,
    );
  });

  it("reveals clicked folder segments including segments after ellipsis", () => {
    const onSelectBreadcrumbFolder = vi.fn();
    render(
      <FileEditorHeader
        lineEnding="lf"
        diskByteLen={0}
        persisting={false}
        dirty={false}
        saving={false}
        transitioning={false}
        path="first/second/third/fourth/fifth/readme.md"
        projectName="Sage"
        onSelectBreadcrumbFolder={onSelectBreadcrumbFolder}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Sage" }));
    fireEvent.click(screen.getByRole("button", { name: "first" }));
    fireEvent.click(screen.getByRole("button", { name: "fourth" }));

    expect(onSelectBreadcrumbFolder.mock.calls).toEqual([
      [""],
      ["first"],
      ["first/second/third/fourth"],
    ]);
    expect(screen.queryByRole("button", { name: "readme.md" })).toBeNull();
    expect(screen.queryByRole("button", { name: "…" })).toBeNull();
  });
});
