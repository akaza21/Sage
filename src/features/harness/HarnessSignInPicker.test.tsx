import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { settleLazyModules } from "../../test/settleLazyModules";
import { useWorkbenchStore } from "../../app/store";
import { ChatHarnessControls } from "../chat/ChatHarnessControls";
import { ChatModelPicker } from "../chat/ChatModelPicker";

vi.mock("../../ports/desktopRuntime", () => ({ isTauriRuntime: () => true }));
vi.mock("../../services/acpDesktop", () => ({
  acpDesktop: { getClaudeAuthStatus: async () => ({ loggedIn: false }) },
}));
const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(initial, true);
});

it("keeps model choices free of harness sign-in status", () => {
  useWorkbenchStore.setState({
    harnessAccount: "signedOut",
    harnessDiscoveryPhase: "signInRequired",
  });
  render(
    <ChatModelPicker
      listboxId="models"
      models={[
        { id: "sonnet", name: "Sonnet", group: "Claude Code" },
        { id: "gpt", name: "GPT", group: "Codex" },
        { id: "pi-model", name: "Pi model", group: "Pi" },
      ]}
      selectedId="gpt"
      disabled={false}
      onSelect={() => undefined}
    />,
  );
  expect(screen.getAllByRole("option").map((row) => row.textContent)).toEqual([
    "Claude Sonnet",
    "GPT",
    "Pi model",
  ]);
  expect(
    screen.queryByText(/signed in|signed out|checking sign-in/i),
  ).toBeNull();
});

it("shows harness choices and availability without sign-in text or actions", async () => {
  useWorkbenchStore.setState({
    harnesses: [
      {
        id: "claude-code",
        name: "Claude Code",
        description: "",
        source: "builtIn",
        installState: "available",
        transport: "acp",
        bindingId: "claude",
        accountModelDiscovery: false,
      },
      {
        id: "codex",
        name: "Codex",
        description: "",
        source: "builtIn",
        installState: "available",
        transport: "acp",
        bindingId: "account",
        accountModelDiscovery: true,
      },
      {
        id: "pi",
        name: "Pi",
        description: "",
        source: "builtIn",
        installState: "notInstalled",
        transport: "acp",
        bindingId: null,
        accountModelDiscovery: false,
      },
    ],
    selectedHarnessId: "codex",
    harnessAccount: "signedOut",
    harnessDiscoveryPhase: "signInRequired",
  });
  render(
    <ChatHarnessControls
      availableBinding
      canPrompt
      modelLabelScope="project-a/chat-a"
      selectedHarnessId="codex"
      selectedModelId={null}
      projectName={null}
      turnBusy={false}
      modelChangeDuringTurn={false}
      sessionConfig={null}
      modePending={false}
      modeError={null}
      focused={false}
      onSetSessionMode={async () => {}}
      onSetSessionConfigOption={async () => {}}
      onSelectHarness={async () => {}}
      onSelectModel={async () => {}}
      onModeRemoved={() => {}}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  await settleLazyModules();
  const dialog = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  expect(
    within(dialog).getByRole("tab", { name: "Claude Code" }),
  ).toBeVisible();
  expect(within(dialog).getByRole("tab", { name: "Codex" })).toBeVisible();
  expect(within(dialog).getByText("1 not installed")).toBeVisible();

  expect(
    within(dialog).queryByText(
      /signed in|signed out|checking sign-in|status unavailable/i,
    ),
  ).toBeNull();
  expect(within(dialog).queryByRole("button", { name: /sign in/i })).toBeNull();
});
