import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import type { HarnessDefinition } from "../../domain/harness";
import { settleLazyModules } from "../../test/settleLazyModules";
import { NewChatDraftSurface } from "./NewChatDraftSurface";

const initial = useWorkbenchStore.getState();

const claude: HarnessDefinition = {
  id: "claude-code",
  name: "Claude Code",
  description: "",
  source: "builtIn",
  transport: "acp",
  installState: "available",
  bindingId: "claude-code-sdk",
  accountModelDiscovery: false,
};

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initial, true);
});

async function seedDraft() {
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "Alpha", roots: [] },
    projects: [
      { id: "project-a", name: "Alpha", rootCount: 0, lastOpenedAt: 1 },
    ],
    projectGeneration: 0,
    projectTransitioning: false,
    harnesses: [claude],
    selectedHarnessId: claude.id,
    harnessDiscoveryPhase: "ready",
    harnessDiscoveryError: null,
    models: [
      { id: "claude-opus-4-6", name: "Claude Opus 4.6", isDefault: true },
    ],
    selectedModelId: "claude-opus-4-6",
  });
  await useWorkbenchStore.getState().openNewChatDraft("project-a");
}

it("generates instant local thumbnail previews on new-chat draft drop, opens lightbox, and revokes URLs on remove and unmount", async () => {
  let nextId = 0;
  const createObjectURL = vi.fn(() => `blob:draft-preview-${++nextId}`);
  const revokeObjectURL = vi.fn();
  vi.stubGlobal(
    "URL",
    Object.assign(URL, { createObjectURL, revokeObjectURL }),
  );

  await seedDraft();
  const { unmount } = render(<NewChatDraftSurface />);
  const file = new File([new Uint8Array([137, 80, 78, 71])], "wireframe.png", {
    type: "image/png",
  });
  const form = screen.getByRole("form");
  fireEvent.drop(form, {
    dataTransfer: { types: ["Files"], files: [file] },
  });
  await waitFor(() =>
    expect(useWorkbenchStore.getState().newChatDraft?.images).toHaveLength(1),
  );
  await settleLazyModules();

  const trigger = await screen.findByRole("button", {
    name: "Preview wireframe.png",
  });
  expect(createObjectURL).toHaveBeenCalledExactlyOnceWith(file);
  expect(trigger.querySelector("img")).toHaveAttribute(
    "src",
    "blob:draft-preview-1",
  );

  fireEvent.click(trigger);
  const dialog = screen.getByRole("dialog", { name: "wireframe.png" });
  expect(dialog.querySelector("img")).toHaveAttribute(
    "src",
    "blob:draft-preview-1",
  );

  fireEvent.click(within(dialog).getByRole("button", { name: "Remove" }));
  await waitFor(() =>
    expect(
      screen.queryByRole("button", { name: "Preview wireframe.png" }),
    ).toBeNull(),
  );
  expect(revokeObjectURL).toHaveBeenCalledWith("blob:draft-preview-1");

  // Drop a second image and verify unmount revokes its preview URL.
  const second = new File([new Uint8Array([137, 80, 78, 71])], "shot2.png", {
    type: "image/png",
  });
  fireEvent.drop(form, {
    dataTransfer: { types: ["Files"], files: [second] },
  });
  await screen.findByRole(
    "button",
    { name: "Preview shot2.png" },
    { timeout: 5000 },
  );
  expect(createObjectURL).toHaveBeenCalledTimes(2);

  unmount();
  expect(revokeObjectURL).toHaveBeenCalledWith("blob:draft-preview-2");
});
