import { expect, test, type Page } from "@playwright/test";

async function seedTwoHarnessesWithEffort(page: Page) {
  await page.evaluate(async () => {
    const { useWorkbenchStore } = await import("/src/app/store.ts");
    const { rememberHarnessModels, harnessModelIdentity } =
      await import("/src/features/harness/state/harnessModelCache.ts");

    const claude = {
      id: "claude",
      name: "Claude Code",
      description: "Claude Code ACP harness",
      brand: "claude" as const,
      installState: "available" as const,
      source: "builtIn" as const,
      accountModelDiscovery: false,
      transport: "acp" as const,
      bindingId: "claude-binding",
    };
    const codex = {
      id: "codex",
      name: "Codex",
      description: "Codex ACP harness",
      brand: "codex" as const,
      installState: "available" as const,
      source: "builtIn" as const,
      accountModelDiscovery: false,
      transport: "acp" as const,
      bindingId: "codex-binding",
    };
    const modelsByHarness: Record<
      string,
      Array<{
        id: string;
        name: string;
        isDefault?: boolean;
        effortLevels?: string[];
      }>
    > = {
      codex: [
        {
          id: "gpt-5.4",
          name: "GPT-5.4",
          isDefault: true,
          effortLevels: ["low", "medium", "high"],
        },
        {
          id: "gpt-5.3-codex",
          name: "GPT-5.3 Codex",
          effortLevels: ["low", "medium", "high"],
        },
      ],
      claude: [
        {
          id: "claude-opus-4-6",
          name: "Claude Opus 4.6",
          isDefault: true,
          effortLevels: ["low", "medium", "high", "max"],
        },
        {
          id: "claude-sonnet-4-6",
          name: "Claude Sonnet 4.6",
          effortLevels: ["low", "medium", "high"],
        },
      ],
    };

    rememberHarnessModels(harnessModelIdentity(codex)!, modelsByHarness.codex);
    rememberHarnessModels(
      harnessModelIdentity(claude)!,
      modelsByHarness.claude,
    );

    const state = useWorkbenchStore.getState();
    const originalSelectHarness = state.selectHarness;
    const originalLoadModels = state.loadHarnessModelsForProjection;
    const applyHarness = (
      harnessId: string,
      preferredModel?: string | null,
    ) => {
      const nextModels = modelsByHarness[harnessId];
      if (!nextModels) return false;
      const nextModel =
        (preferredModel &&
          nextModels.some((m) => m.id === preferredModel) &&
          preferredModel) ||
        nextModels.find((m) => m.isDefault)?.id ||
        nextModels[0]?.id ||
        null;
      useWorkbenchStore.setState({
        selectedHarnessId: harnessId,
        selectedModelId: nextModel,
        models: nextModels,
        harnessDiscoveryPhase: "ready",
        harnessDiscoveryError: null,
      });
      return true;
    };
    useWorkbenchStore.setState({
      harnesses: [codex, claude],
      selectedHarnessId: "codex",
      selectedModelId: "gpt-5.4",
      models: modelsByHarness.codex,
      harnessDiscoveryPhase: "ready",
      selectHarness: async (
        harnessId: string,
        _refresh?: boolean,
        preferredModel?: string | null,
      ) => {
        if (!applyHarness(harnessId, preferredModel)) {
          await originalSelectHarness(harnessId);
        }
      },
      loadHarnessModelsForProjection: async (
        harnessId: string,
        preferredModel?: string | null,
        generation?: number,
        projectId?: string,
      ) => {
        if (!applyHarness(harnessId, preferredModel)) {
          await originalLoadModels(
            harnessId,
            preferredModel ?? null,
            generation ?? useWorkbenchStore.getState().projectGeneration,
            projectId ?? "",
          );
        }
      },
    });
  });
}

async function expectPopoverInsideViewport(
  page: Page,
  width: number,
  height: number,
) {
  const dialog = page.getByRole("dialog", { name: "Harness and model" });
  await expect(dialog).toBeVisible();
  const box = await dialog.boundingBox();
  expect(box).not.toBeNull();
  expect(box!.x).toBeGreaterThanOrEqual(0);
  expect(box!.y).toBeGreaterThanOrEqual(0);
  expect(box!.x + box!.width).toBeLessThanOrEqual(width + 1);
  expect(box!.y + box!.height).toBeLessThanOrEqual(height + 1);
  const overflow = await dialog.evaluate((el) => ({
    scrollWidth: el.scrollWidth,
    clientWidth: el.clientWidth,
  }));
  expect(overflow.scrollWidth).toBeLessThanOrEqual(overflow.clientWidth + 1);
}

test("composer model menu switches models, harnesses, and thinking effort without clipping or errors (FE-5)", async ({
  page,
}) => {
  const consoleErrors: string[] = [];
  const pageErrors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => {
    pageErrors.push(String(err));
  });

  await page.setViewportSize({ width: 1380, height: 880 });
  await page.addInitScript(() => {
    localStorage.setItem(
      "sage.workbench.layout.v1",
      JSON.stringify({
        editorToolRailWidth: 264,
        agentChatSplitPercent: 50,
        windowMode: "agent",
      }),
    );
  });
  await page.goto("/");
  await expect(page.locator("main.workbench")).toBeVisible();
  await seedTwoHarnessesWithEffort(page);
  await page.getByRole("button", { name: "New chat", exact: true }).click();

  const trigger = page.getByRole("button", { name: "Harness and model" });
  await expect(trigger).toBeVisible();
  await expect(trigger).toContainText("GPT-5.4");

  // 1. Open menu at desktop viewport and verify zero clipping.
  await trigger.click();
  await expectPopoverInsideViewport(page, 1380, 880);

  // 2. Switch model within Codex.
  const codexAlt = page.getByRole("option", { name: /GPT-5\.3 Codex/i });
  await expect(codexAlt).toBeVisible();
  await codexAlt.click();
  await expect(trigger).toContainText("GPT-5.3 Codex");
  await expect(
    page.getByRole("dialog", { name: "Harness and model" }),
  ).toHaveCount(0);

  // 3. Re-open, switch harness tab to Claude Code, verify derived model list updates, and pick a model.
  await trigger.click();
  const claudeTab = page.getByRole("tab", { name: "Claude Code" });
  await expect(claudeTab).toBeVisible();
  await claudeTab.click();
  await expect(claudeTab).toHaveAttribute("aria-selected", "true");
  const claudeSonnet = page.getByRole("option", {
    name: /Claude Sonnet 4\.6/i,
  });
  await expect(claudeSonnet).toBeVisible();

  // Filter models inside the menu.
  const filter = page.getByRole("textbox", { name: "Filter models" });
  await filter.fill("Sonnet");
  await expect(
    page.getByRole("option", { name: /Claude Opus 4\.6/i }),
  ).toHaveCount(0);
  await claudeSonnet.click();
  await expect(trigger).toContainText("Claude Sonnet 4.6");

  // 4. Re-open and change thinking effort radio pill.
  await trigger.click();
  const highEffort = page.getByRole("radio", { name: "High" });
  await expect(highEffort).toBeVisible();
  await highEffort.click();
  await expect(highEffort).toHaveAttribute("aria-checked", "true");
  await expect(trigger).toContainText("High");

  // 5. Star the model and verify it appears in the Starred tab.
  await page.getByRole("button", { name: /Star Claude Sonnet 4\.6/i }).click();
  const starredTab = page.getByRole("tab", { name: "Starred" });
  await starredTab.click();
  await expect(
    page.getByRole("option", { name: /Claude Sonnet 4\.6/i }),
  ).toBeVisible();

  // Dismiss via Escape.
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("dialog", { name: "Harness and model" }),
  ).toHaveCount(0);

  // 6. Narrow viewport clipping check (820x720).
  await page.setViewportSize({ width: 820, height: 720 });
  await trigger.click();
  await expectPopoverInsideViewport(page, 820, 720);
  await page.keyboard.press("Escape");

  expect(consoleErrors).toEqual([]);
  expect(pageErrors).toEqual([]);
});
