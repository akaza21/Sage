import { useRef, useState } from "react";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import { ExtensionsPopover } from "./ComposerExtensions";
import { ComposerOptionsMenu } from "./ComposerSectionMenu";

const initialStore = useWorkbenchStore.getState();

afterEach(() => {
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  delete (window as { __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown })
    .__TAURI_EVENT_PLUGIN_INTERNALS__;
  vi.restoreAllMocks();
  useWorkbenchStore.setState(initialStore, true);
});

describe("ComposerSectionMenu sticky search and grouped slash commands", () => {
  it("pins search in a sticky header, drops nested command inputs, and inserts slash commands into the composer textarea", async () => {
    (
      window as { __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown }
    ).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: () => {},
    };
    (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
      transformCallback: () => 1,
      invoke: async (cmd: string) => {
        if (cmd === "list_draft_commands") {
          return [
            {
              name: "fast",
              description: "Toggle fast mode",
              inputHint: "[on|off]",
              source: "harness",
            },
            {
              name: "review",
              description: "Review a pull request",
              inputHint: "<pr>",
              source: "harness",
            },
            {
              name: "clear",
              description: "Clear transcript",
              inputHint: null,
              source: "harness",
            },
          ];
        }
        return [];
      },
    };
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Alpha", roots: [] },
      selectedHarnessId: "claude-code",
      newChatDraft: {
        id: {},
        projectId: "project-a",
        text: "",
        harnessId: "claude-code",
        modelId: null,
        access: null,
        effort: null,
        submission: { status: "released" },
        error: null,
      },
      harnesses: [
        {
          id: "claude-code",
          name: "Claude Code",
          description: "",
          source: "builtIn",
          transport: "acp",
          installState: "available",
          bindingId: "claude-binding",
          accountModelDiscovery: false,
        },
      ],
    });

    function Fixture() {
      const triggerRef = useRef<HTMLButtonElement>(null);
      const [open, setOpen] = useState(true);
      const [text, setText] = useState("");
      return (
        <form>
          <textarea
            id="composer-input"
            aria-label="Message"
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <button
            ref={triggerRef}
            type="button"
            onClick={() => setOpen((was) => !was)}
          >
            Options
          </button>
          {open ? (
            <ComposerOptionsMenu
              extensions={ExtensionsPopover}
              id="composer-options"
              selectionKey="claude-code"
              focused={false}
              onModeRemoved={() => {}}
              triggerRef={triggerRef}
              onDismiss={() => setOpen(false)}
              onClose={() => setOpen(false)}
              draftPickers={{
                access: null,
                effort: null,
                onAccessChange: () => {},
                onEffortChange: () => {},
              }}
              harnessName="Claude Code"
              sessionConfig={null}
              pending={false}
              disabled={false}
              onSetSessionMode={async () => {}}
              onSetSessionConfigOption={async () => {}}
            />
          ) : null}
        </form>
      );
    }

    render(<Fixture />);
    const fastRow = await screen.findByRole("menuitem", {
      name: /\/fast/i,
    });
    const menu = screen.getByRole("menu", {
      name: "Composer options menu",
    });

    // Sticky header holds the search input; scrollable list sits underneath
    const header = menu.querySelector(".composer-menu__header");
    const list = menu.querySelector(".composer-menu__list");
    expect(header).not.toBeNull();
    expect(list).not.toBeNull();
    const search = within(header as HTMLElement).getByRole("searchbox", {
      name: "Search composer options",
    });
    expect(search).toBeVisible();

    // Assert ZERO nested <input> inside command rows and inline hint badge beside /fast
    expect(list!.querySelectorAll("input")).toHaveLength(0);
    expect(fastRow.querySelector(".composer-menu__hint")).toHaveTextContent(
      "[on|off]",
    );

    // Search filters commands while keeping the sticky header intact
    fireEvent.change(search, { target: { value: "review" } });
    expect(
      within(list as HTMLElement).getByRole("menuitem", { name: /\/review/i }),
    ).toBeVisible();
    expect(
      within(list as HTMLElement).queryByRole("menuitem", { name: /\/fast/i }),
    ).toBeNull();
    fireEvent.change(search, { target: { value: "" } });

    // Clicking /fast closes menu and inserts "/fast " into composer with focus and caret at end
    fireEvent.click(
      within(list as HTMLElement).getByRole("menuitem", { name: /\/fast/i }),
    );
    const textarea = screen.getByRole("textbox", {
      name: "Message",
    }) as HTMLTextAreaElement;
    await waitFor(() => expect(textarea.value).toBe("/fast "));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(textarea).toHaveFocus();
    expect(textarea.selectionStart).toBe(6);
    expect(textarea.selectionEnd).toBe(6);
  });
});
