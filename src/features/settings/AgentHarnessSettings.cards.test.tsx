import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../app/store";
import type { HarnessDefinition } from "../../domain/harness";
import {
  refreshHarnessSignIn,
  resetHarnessSignInForTest,
} from "../harness/harnessSignIn";
import { AgentSettingsSurface } from "./AgentSettingsSurface";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import type * as AcpDesktopModule from "../../services/acpDesktop";
import { harness } from "../../test/__tests__/factories";

vi.mock("../../ports/desktopRuntime", () => ({ isTauriRuntime: () => true }));
const claude = vi.hoisted(() => ({ loggedIn: true, at: 100 }));
vi.mock("../../services/acpDesktop", async (importOriginal) => {
  const actual = await importOriginal<typeof AcpDesktopModule>();
  return {
    acpDesktop: {
      ...actual.acpDesktop,
      getClaudeAuthStatus: async () => ({
        loggedIn: claude.loggedIn,
        accountReadStartedAt: ++claude.at,
      }),
    },
  };
});

const workbench = useWorkbenchStore.getState();
const available = (
  id: string,
  name: string,
  extra: Partial<HarnessDefinition> = {},
) =>
  harness({
    description: "Discovered adapter",
    id,
    name,
    bindingId: `${id}-binding`,
    version: "1.0.0",
    ...extra,
  }) as HarnessDefinition;
const cliSignIn = {
  command: "cli auth login",
  hint: "Complete sign-in in the terminal.",
  statusCheck: "claudeCli",
} as const;

beforeEach(() => {
  resetHarnessSignInForTest();
  useAgentSettingsState.getState().open("Harnesses");
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "A", roots: [] },
    projectTransitioning: false,
    selectedHarnessId: "codex",
    harnessDiscoveryPhase: "ready",
    harnesses: [
      harness({
        description: "Discovered adapter",
        id: "missing",
        name: "Missing",
        installState: "notInstalled",
        bindingId: null,
        installCommand: "npm install -g missing-cli",
      }),
      harness({
        description: "Discovered adapter",
        id: "blocked",
        name: "Blocked",
        installState: "unavailable",
        bindingId: null,
        version: "0.1.0",
        unavailableReason: "nodeAbsent",
      }),
      harness({
        description: "Discovered adapter",
        id: "unavailable-binding:gone",
        name: "Unavailable harness",
        installState: "unavailable",
        bindingId: "gone",
        unavailableReason: "bindingMissing",
      }),
      available("pi", "Pi", {
        brand: "pi",
        resolvedPath: "/usr/local/bin/pi",
        binarySource: "path",
        update: { latestVersion: "1.1.0", command: "npm i -g pi" },
      }),
      available("codex", "Codex", {
        brand: "codex",
        resolvedPath: "/custom/bin/codex",
        binarySource: "override",
        configDirEnvVar: "CODEX_HOME",
      }),
    ],
  });
});

afterEach(() => {
  resetHarnessSignInForTest();
  useWorkbenchStore.setState(workbench, true);
});

const card = async (name: string) =>
  (await screen.findByRole("heading", { level: 3, name })).closest(
    "section",
  ) as HTMLElement;

it("renders provider cards grouped by status, sorted alphabetically, with inline metadata and contextual actions", async () => {
  render(<AgentSettingsSurface />);
  const codex = await card("Codex");
  expect(within(codex).getByText("Available")).toBeVisible();
  expect(within(codex).getByText("Active")).toBeVisible();
  expect(within(codex).getByText("/custom/bin/codex")).toBeVisible();
  expect(within(codex).getByText("Custom")).toBeVisible();
  expect(
    within(codex).getByRole("button", { name: "Copy Codex path" }),
  ).toBeVisible();

  const pi = await card("Pi");
  expect(within(pi).getByText("Available")).toBeVisible();
  expect(within(pi).getByText("v1.0.0")).toBeVisible();
  expect(within(pi).getByText("Update 1.1.0")).toBeVisible();
  expect(within(pi).getByText("/usr/local/bin/pi")).toBeVisible();
  expect(pi.querySelector('[data-harness-icon="pi"]')).not.toBeNull();
  expect(
    within(pi).getByRole("button", { name: "Set active: Pi" }),
  ).toBeVisible();
  expect(
    within(pi).getByRole("button", { name: "Configure Pi" }),
  ).toHaveAttribute("aria-expanded", "false");

  const blocked = await card("Blocked");
  expect(within(blocked).getByText("Unavailable")).toBeVisible();
  expect(
    within(blocked).getByText("Blocked needs Node.js installed."),
  ).toBeVisible();
  expect(
    within(blocked).getByRole("button", { name: "Configure Blocked" }),
  ).toBeVisible();
  expect(blocked.querySelector('[data-harness-icon="generic"]')).not.toBeNull();

  const missing = await card("Missing");
  expect(within(missing).getByText("Not installed")).toBeVisible();
  expect(within(missing).getByText("npm install -g missing-cli")).toBeVisible();
  expect(
    within(missing).getByRole("button", {
      name: "Copy install command for Missing",
    }),
  ).toBeVisible();

  // Codex sorts before Pi alphabetically inside Available harnesses.
  expect(
    screen
      .getAllByRole("heading", { level: 3 })
      .filter((heading) => heading.closest("section[aria-labelledby]"))
      .map((heading) => heading.textContent),
  ).toEqual(["Codex", "Pi", "Blocked", "Missing"]);
  expect(
    screen
      .getAllByRole("group")
      .map((group) => group.getAttribute("aria-label"))
      .filter(Boolean),
  ).toEqual([
    "Available harnesses",
    "Unavailable harnesses",
    "Harnesses not installed",
  ]);
});

it("leaves out a Chat's missing-binding placeholder, which is no harness on this computer", async () => {
  render(<AgentSettingsSurface />);
  await card("Pi");
  expect(screen.queryByText("Unavailable harness")).toBeNull();
});

it("shows the native sign-in probe's answer and drops the login command once signed in", async () => {
  useWorkbenchStore.setState({
    harnesses: [available("cli", "CLI agent", { signIn: cliSignIn })],
  });
  claude.loggedIn = true;
  await refreshHarnessSignIn("cli");
  render(<AgentSettingsSurface />);
  const signedIn = await card("CLI agent");
  expect(within(signedIn).getByText("Ready")).toBeVisible();
  expect(within(signedIn).getByText("Signed in.")).toBeVisible();
  expect(within(signedIn).queryByText(/not exposed/)).toBeNull();
  expect(within(signedIn).queryByText(/cli auth login/)).toBeNull();
});

it("marks a signed-out harness as needing sign-in with inline command and lazy drawer hint", async () => {
  useWorkbenchStore.setState({
    harnesses: [available("cli", "CLI agent", { signIn: cliSignIn })],
  });
  claude.loggedIn = false;
  await refreshHarnessSignIn("cli");
  render(<AgentSettingsSurface />);
  const signedOut = await card("CLI agent");
  expect(within(signedOut).getByText("Sign-in needed")).toBeVisible();
  expect(within(signedOut).getByText("Not signed in.")).toBeVisible();
  expect(within(signedOut).getByText("cli auth login")).toBeVisible();
  fireEvent.click(
    within(signedOut).getByRole("button", { name: "Configure CLI agent" }),
  );
  expect(
    await within(signedOut).findByText(
      (_, node) =>
        node?.tagName === "P" &&
        node.textContent ===
          "Run cli auth login in a terminal. Complete sign-in in the terminal.",
    ),
  ).toBeVisible();
});

it("keeps a harness's configuration drawer collapsed until Configure is clicked", async () => {
  useWorkbenchStore.setState({
    harnesses: [
      available("pi", "Pi", {
        signIn: { command: "pi", hint: "Then run /login." },
      }),
    ],
  });
  render(<AgentSettingsSurface />);
  const pi = await card("Pi");
  expect(within(pi).getByText("pi")).toBeVisible();
  expect(within(pi).queryByLabelText("Binary path override")).toBeNull();
  const configure = within(pi).getByRole("button", { name: "Configure Pi" });
  expect(configure).toHaveAttribute("aria-expanded", "false");
  fireEvent.click(configure);
  expect(configure).toHaveAttribute("aria-expanded", "true");
  expect(
    await within(pi).findByLabelText("Binary path override"),
  ).toBeVisible();
  expect(
    within(pi).getByText(
      (_, node) =>
        node?.tagName === "P" &&
        node.textContent === "Run pi in a terminal. Then run /login.",
    ),
  ).toBeVisible();
});

it("rechecks a signed-out probe when the window regains focus", async () => {
  useWorkbenchStore.setState({
    harnesses: [available("cli", "CLI agent", { signIn: cliSignIn })],
  });
  claude.loggedIn = false;
  await refreshHarnessSignIn("cli");
  render(<AgentSettingsSurface />);
  const cli = await card("CLI agent");
  expect(within(cli).getByText("Not signed in.")).toBeVisible();
  // Let the mount-time recheck settle before the user signs in elsewhere.
  await act(async () => {});
  claude.loggedIn = true;
  fireEvent.focus(window);
  expect(await within(cli).findByText("Signed in.")).toBeVisible();
  expect(within(cli).getByText("Ready")).toBeVisible();
});

it("says a harness is still being detected instead of calling it unavailable", async () => {
  useWorkbenchStore.setState({
    harnesses: [
      harness({
        description: "Discovered adapter",
        id: "d",
        name: "Detecting one",
        installState: "detecting",
        bindingId: null,
      }),
    ],
  });
  render(<AgentSettingsSurface />);
  const detecting = await card("Detecting one");
  expect(within(detecting).getByText("Checking")).toBeVisible();
  expect(within(detecting).queryByText("Unavailable")).toBeNull();
  expect(within(detecting).queryByRole("button")).toBeNull();
});
