import { EditorView } from "@codemirror/view";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { resetBrowserDesktopForTests } from "../../tests/ui/simulator/browserDesktop";
import { browserRef } from "../../tests/ui/simulator/browserWorkspaceFixture";
import { useWorkbenchStore } from "../app/store";
import { settleLazyModules } from "../test/settleLazyModules";
import { compactQuery, stubMatchMedia } from "../test/viewport";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";

const initialState = useWorkbenchStore.getState();
const resource = browserRef("src/current.ts");
const disk = "// Browser projection for src/current.ts";

beforeEach(async () => {
  localStorage.clear();
  resetBrowserDesktopForTests();
  writeWorkbenchLayout({ windowMode: "editor" });
  await useWorkbenchStore.getState().initialize();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
  localStorage.clear();
});

async function openCurrentFile() {
  await act(() => useWorkbenchStore.getState().openFile(resource));
  await settleLazyModules();
  return screen.findByRole("textbox", { name: "Edit src/current.ts" });
}

const fileTabId = () =>
  useWorkbenchStore
    .getState()
    .tabs.find((tab) => tab.resource?.relativePath === resource.relativePath)
    ?.id;

it("mounts the editor only while a File is active and destroys it when Chat becomes active", async () => {
  stubMatchMedia(compactQuery(false));
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const editor = await openCurrentFile();
  const view = EditorView.findFromDOM(editor);
  if (!view) throw new Error("Expected a mounted CodeMirror editor");
  const destroy = vi.spyOn(view, "destroy");
  const fileTab = fileTabId();

  await act(() => useWorkbenchStore.getState().activateTab("tab-chat"));
  await settleLazyModules();

  expect(screen.getByRole("region", { name: "Editor welcome" })).toBeVisible();
  expect(container.querySelector(".cm-editor")).toBeNull();
  expect(destroy).toHaveBeenCalledOnce();

  await act(() => useWorkbenchStore.getState().activateTab(fileTab!));
  await settleLazyModules();
  const reopened = await screen.findByRole("textbox", {
    name: "Edit src/current.ts",
  });
  expect(reopened).toHaveTextContent(disk);
  expect(EditorView.findFromDOM(reopened)).not.toBe(view);
});

it("releases the fully covered editor and restores its document when the drawer closes", async () => {
  stubMatchMedia(compactQuery(true));
  useWorkbenchStore.setState({ sidebarOpen: false });
  const { container } = render(<Workbench />);
  await settleLazyModules();
  const editor = await openCurrentFile();
  const view = EditorView.findFromDOM(editor);
  if (!view) throw new Error("Expected a mounted CodeMirror editor");

  act(() => useWorkbenchStore.getState().toggleSidebar());
  expect(container.querySelector(".cm-editor")).toBeNull();
  expect(view.dom.isConnected).toBe(false);
  expect(container.querySelector(".center-region")).toHaveAttribute("inert");

  act(() => useWorkbenchStore.getState().toggleSidebar());
  await settleLazyModules();
  const restored = await screen.findByRole("textbox", {
    name: "Edit src/current.ts",
  });
  expect(restored).toBeVisible();
  expect(restored).toHaveTextContent(disk);
  expect(EditorView.findFromDOM(restored)).not.toBe(view);
});
