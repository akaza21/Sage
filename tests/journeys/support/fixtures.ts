import { test as base, expect, type Page } from "@playwright/test";
import {
  Backend,
  createWorkspace,
  paths,
  type WorkspaceFiles,
} from "./backend";

/** A small TypeScript project; journeys may replace it. */
export const DEFAULT_FILES: WorkspaceFiles = {
  "README.md": "# Journey workspace\n\nA project for Sage's journeys.\n",
  "src/example.ts": "export const example = 1;\n",
  "src/greeting.ts":
    "export function greeting(name: string) {\n  return `Hello, ${name}`;\n}\n",
  "src/math/sum.ts":
    "export function sum(values: number[]) {\n  return values.reduce((total, value) => total + value, 0);\n}\n",
};

type Fixtures = {
  /** The files committed into the journey's git workspace. */
  workspaceFiles: WorkspaceFiles;
  backend: Backend;
  /** The page, paired with the backend and showing the workbench. */
  sage: Page;
};

export const test = base.extend<Fixtures>({
  workspaceFiles: [DEFAULT_FILES, { option: true }],
  backend: async ({ workspaceFiles }, provide) => {
    createWorkspace(workspaceFiles);
    const backend = new Backend();
    await backend.start();
    await provide(backend);
    await backend.stop();
  },
  sage: async ({ page, backend }, provide) => {
    void backend;
    await openSage(page);
    await provide(page);
  },
});

export { expect };
export type { Page };

/**
 * Loads the app, which pairs with the running backend by itself, and waits
 * until it has opened the journey's project, which the sidebar then names.
 * Until then a new chat's draft can still be replaced by the project load.
 */
export async function openSage(page: Page) {
  await page.goto("/");
  await expect(page.locator("main.workbench")).toBeVisible({
    timeout: 60_000,
  });
  // TODO(owner bug): draft race at startup. A new chat's draft opened before
  // the project finishes loading is replaced by the load: the typed prompt is
  // cleared, or Enter sends nothing. Remove this wait once that is fixed.
  await expect(
    page
      .getByRole("complementary", { name: "Projects and chats" })
      .getByText("Local workspace", { exact: true }),
  ).toBeVisible();
}

/** Calls a backend command the way the app does, through the bridge. */
export function invoke<T>(
  page: Page,
  command: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  return page.evaluate(
    ({ command, args }) =>
      (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (command: string, args: unknown) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__.invoke(command, args),
    { command, args },
  ) as Promise<T>;
}

/**
 * Starts a new chat in the journey's project with the named agent and sends
 * `prompt`. (The sidebar's top New chat starts one without a project.)
 */
export async function startChat(
  page: Page,
  prompt: string,
  agent = "Replay agent",
) {
  await page
    .getByRole("complementary", { name: "Projects and chats" })
    .getByRole("button", { name: "New chat in workspace" })
    .click();
  const draft = page.getByRole("region", { name: "New chat draft" });
  await draft.getByRole("button", { name: "Harness" }).click();
  await page
    .getByRole("dialog", { name: "Harness" })
    .getByRole("option", { name: new RegExp(`^${agent} — available`, "u") })
    .click();
  await expect(draft.getByRole("button", { name: "Harness" })).toContainText(
    agent,
  );
  // TODO(owner bug): typing lost after a harness switch. Text typed while the
  // draft is still switching harness (the Model picker still shows the old
  // harness's model) never reaches the draft, so Enter sends nothing. The
  // replay agent lists no models; wait for the picker to show that.
  await expect(draft.getByRole("button", { name: "Model" })).toHaveText(
    "Model",
  );
  await expect(draft.getByRole("button", { name: "Model" })).toBeDisabled();
  const composer = draft.getByRole("combobox", { name: "Message agent" });
  await composer.fill(prompt);
  await expect(composer).toHaveValue(prompt);
  await expect(
    draft.getByRole("button", { name: "Send message" }),
  ).toBeEnabled();
  await composer.press("Enter");
  // The draft becomes the new chat.
  await expect(draft).toHaveCount(0);
}

/** The Agent / Editor window toggle in the title bar. */
export async function switchMode(page: Page, mode: "Agent" | "Editor") {
  await page
    .getByRole("radiogroup", { name: "Window mode" })
    .getByText(mode, { exact: true })
    .click();
}

/**
 * Registers the fake ACP agent as one of the user's ACP agents, replaying
 * `fixtureCase` (a journey case of crates/sage-acp-protocol) for each chat.
 */
export async function addFakeAgent(
  page: Page,
  fixtureCase: string,
  name = "Replay agent",
) {
  await invoke(page, "save_custom_acp_agent", {
    agent: {
      id: null,
      name,
      executable: paths.fakeAgent,
      args: ["--case", fixtureCase, "--seed", "0"],
      env: [],
    },
  });
}
