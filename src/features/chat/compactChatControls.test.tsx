import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRef, useRef, useState } from "react";
import { ComposerModelControls } from "./ComposerModelControls";
import { ComposerQueuedPrompts } from "./ComposerQueuedPrompts";
import { ChatHarnessControls } from "./ChatHarnessControls";
import { ProjectScopeChip } from "./ProjectScopeChip";
import { useSessionAccessModeStore } from "../../app/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import type { QueuedChatPrompt } from "../../domain/chatOwnership";

const initialAccess = useSessionAccessModeStore.getState();
const initialWorkbench = useWorkbenchStore.getState();
beforeEach(() =>
  useSessionAccessModeStore.setState({
    ready: true,
    modes: { fixture: "readOnly" },
  }),
);
afterEach(() => {
  cleanup();
  useSessionAccessModeStore.setState(initialAccess, true);
  useWorkbenchStore.setState(initialWorkbench, true);
});

describe("Compact chat controls", () => {
  it("keeps project selection accessible without other registered projects", async () => {
    useWorkbenchStore.setState({
      projects: [],
      project: { id: "alpha", name: "Alpha", roots: [] },
    });
    render(<ProjectScopeChip projectName="Alpha" />);
    expect(
      screen.getByRole("button", { name: "Project: Alpha" }),
    ).toHaveAttribute("title", "Change the project for this chat");
    fireEvent.click(screen.getByRole("button", { name: "Project: Alpha" }));
    expect(
      await screen.findByRole("option", { name: "New project" }),
    ).toBeVisible();
    expect(
      screen.getByRole("option", { name: "Don't work in a project" }),
    ).toBeVisible();
  });

  it("opens access options from a shield, returns Escape to that opener, and toggles closed on a second pointer click", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "access-fixture",
          name: "Native fixture",
          description: "",
          installState: "available",
          source: "development",
          transport: "acp",
          bindingId: "fixture",
          accountModelDiscovery: false,
          accessModes: [
            {
              id: "readOnly",
              label: "Read-only",
              description: "Read workspace files; no writes or network.",
            },
          ],
        },
      ],
    });
    render(
      <ChatHarnessControls
        availableBinding
        canPrompt
        modelLabelScope="compact"
        sessionHarnessId={null}
        sessionModelId={null}
        selectedHarnessId="access-fixture"
        selectedModelId={null}
        projectName={null}
        turnBusy={false}
        sessionConfig={null}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={() => Promise.resolve()}
        onSetSessionConfigOption={() => Promise.resolve()}
        onSelectHarness={() => Promise.resolve()}
        onSelectModel={() => {}}
        onModeRemoved={() => {}}
      />,
    );
    const trigger = screen.getByRole("button", { name: "Access options" });
    expect(trigger).toHaveAccessibleDescription(
      "Read workspace files; no writes or network. Applies to this chat from your next message.",
    );
    expect(trigger.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("menu", {
      name: "Access mode",
    });
    expect(dialog.parentElement).toBe(document.body);
    expect(
      screen.getByRole("menuitemradio", { name: "Read-only" }),
    ).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(trigger).toHaveFocus();
    fireEvent.click(trigger);
    fireEvent.pointerDown(trigger);
    fireEvent.click(trigger);
    expect(screen.queryByRole("menu", { name: "Access mode" })).toBeNull();
  });

  it("gives the model trigger a meaningful icon and the confirmed identity as its description", () => {
    render(
      <ComposerModelControls
        triggerRef={createRef()}
        panelId="models"
        open={false}
        onToggle={() => {}}
        onDismiss={() => {}}
        choices={[
          { id: "model", name: "Advertised long model" },
          { id: "other", name: "Other model" },
        ]}
        selectedId="model"
        modelLabel="Advertised long model"
        effortLabel={null}
        contextWindow={null}
        effortOption={undefined}
        disabled={false}
        pending={false}
        onSelectModel={() => {}}
        onSetOption={() => Promise.resolve()}
      />,
    );
    const trigger = screen.getByRole("button", { name: "Model" });
    expect(trigger).toHaveAttribute(
      "aria-description",
      "Advertised long model",
    );
    expect(trigger).toHaveAttribute("data-selected-id", "model");
    expect(
      trigger.querySelector(".composer__model-icon.lucide-sparkles"),
    ).toHaveAttribute("aria-hidden", "true");
    expect(trigger.querySelector(".lucide-settings")).toBeNull();
  });

  it("retries a blocked queued message from its row", () => {
    const retry = vi.fn();
    render(
      <ComposerQueuedPrompts
        prompts={[
          {
            id: "queued",
            text: "Long queued prompt",
            attachedContext: [],
            bindingId: "binding",
            modelId: null,
            status: "blocked",
          },
        ]}
        disabled={false}
        onRetry={retry}
      />,
    );
    expect(screen.getByText("Needs retry")).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", {
        name: "Retry queued message: Long queued prompt",
      }),
    );
    expect(retry).toHaveBeenCalledWith("queued");
  });

  it.each([
    ["First", ["First", "Middle", "Last"], "Middle"],
    ["Middle", ["First", "Middle", "Last"], "Last"],
    ["Last", ["First", "Middle", "Last"], "Middle"],
    ["Only", ["Only"], null],
  ] as const)(
    "moves focus after deleting %s from %j to %s",
    (selected, names, target) => {
      function QueueHarness() {
        const composerRef = useRef<HTMLTextAreaElement>(null);
        const [prompts, setPrompts] = useState<QueuedChatPrompt[]>(
          names.map((text) => ({
            id: text,
            text,
            attachedContext: [],
            bindingId: "binding",
            modelId: null,
            status: "queued",
          })),
        );
        return (
          <form>
            <ComposerQueuedPrompts
              composerRef={composerRef}
              prompts={prompts}
              disabled={false}
              onDelete={(id) =>
                setPrompts((current) =>
                  current.filter((prompt) => prompt.id !== id),
                )
              }
            />
            <textarea ref={composerRef} aria-label="Message agent" />
          </form>
        );
      }
      render(<QueueHarness />);
      const trigger = screen.getByRole("button", {
        name: `Delete queued message: ${selected}`,
      });
      fireEvent.click(trigger);
      expect(trigger).not.toBeInTheDocument();
      expect(
        target
          ? screen.getByRole("button", {
              name: `Delete queued message: ${target}`,
            })
          : screen.getByRole("textbox", { name: "Message agent" }),
      ).toHaveFocus();
    },
  );

  it.each([
    ["First", ["First", "Last"], "Last"],
    ["Last", ["First", "Last"], "First"],
    ["Only", ["Only"], null],
  ] as const)(
    "preserves focus after deleting %s through pending acknowledgement and removal",
    async (selected, names, target) => {
      let acknowledgeDelete!: () => void;
      const acknowledgement = new Promise<void>((resolve) => {
        acknowledgeDelete = resolve;
      });
      function QueueHarness() {
        const composerRef = useRef<HTMLTextAreaElement>(null);
        const [prompts, setPrompts] = useState<QueuedChatPrompt[]>(
          names.map((text) => ({
            id: text,
            text,
            attachedContext: [],
            bindingId: "binding",
            modelId: null,
            status: "queued",
          })),
        );
        return (
          <form>
            <ComposerQueuedPrompts
              composerRef={composerRef}
              prompts={prompts}
              disabled={false}
              onDelete={async (id) => {
                setPrompts((current) =>
                  current.map((prompt) =>
                    prompt.id === id
                      ? { ...prompt, status: "deleting" }
                      : prompt,
                  ),
                );
                await acknowledgement;
                setPrompts((current) =>
                  current.filter((prompt) => prompt.id !== id),
                );
              }}
            />
            <textarea ref={composerRef} aria-label="Message agent" />
          </form>
        );
      }
      render(<QueueHarness />);
      const trigger = screen.getByRole("button", {
        name: `Delete queued message: ${selected}`,
      });
      fireEvent.click(trigger);
      const destination = target
        ? screen.getByRole("button", {
            name: `Delete queued message: ${target}`,
          })
        : screen.getByRole("textbox", { name: "Message agent" });
      expect(trigger).toBeInTheDocument();
      expect(trigger).toBeDisabled();
      expect(destination).toHaveFocus();
      await act(async () => {
        acknowledgeDelete();
      });
      expect(trigger).not.toBeInTheDocument();
      expect(destination).toHaveFocus();
    },
  );
});
