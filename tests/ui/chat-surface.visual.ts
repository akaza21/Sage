import { expect, test } from "@playwright/test";
import {
  expectSurfaceRendered,
  openScenario,
  settleChatProjections,
  settleTranscriptAtStart,
} from "./shared/visualBrowserPrimitives";

test.use({ deviceScaleFactor: 1 });

for (const { width, height } of [
  { width: 1280, height: 800 },
  { width: 1872, height: 1080 },
]) {
  test(`chat header, notice and rows at DPR 1 (${width})`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({ width, height });
    await openScenario(page, "agent-single", "agent");
    await settleChatProjections(page);
    await page.evaluate(async () => {
      const fixture = await import("/tests/ui/fixtures/chatSurfaceFixture.ts");
      fixture.installChatSurfaceFixture(true);
    });
    await expect(
      page.getByRole("button", { name: "Harness", exact: true }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Rename chat", exact: true }),
    ).toHaveCount(0);
    expect(await page.evaluate(() => window.devicePixelRatio)).toBe(1);
    const header = page.locator(".agent-task-header");
    await expectSurfaceRendered(header);
    await testInfo.attach("chat-geometry", {
      contentType: "application/json",
      body: JSON.stringify(
        await header.evaluate((element) => {
          const headerStyle = getComputedStyle(element);
          const reading = document.querySelector(".message-list__content")!;
          const prose = document.querySelector(".acp-markdown")!;
          return {
            headerHeight: element.getBoundingClientRect().height,
            headerMinHeight: headerStyle.minHeight,
            chromeRow: headerStyle.getPropertyValue("--chrome-row-height"),
            space2: headerStyle.getPropertyValue("--space-2"),
            readingWidth: reading.getBoundingClientRect().width,
            proseSize: getComputedStyle(prose).fontSize,
            proseLeading: getComputedStyle(prose).lineHeight,
          };
        }),
      ),
    });
    await page.getByRole("button", { name: "Harness", exact: true }).click();
    const compatibility = page
      .getByRole("dialog", { name: "Harness", exact: true })
      .locator(".notice--warning");
    await expectSurfaceRendered(compatibility);
    await page.getByRole("button", { name: "Dismiss build notice" }).click();
    await expect(compatibility).toHaveCount(0);
    await page.keyboard.press("Escape");
    await settleTranscriptAtStart(page);
    await expectSurfaceRendered(page.locator(".message-list"));
    await page.screenshot({
      path: testInfo.outputPath("chat-surface-full.png"),
    });
    const actions = page.getByRole("group", { name: "Message actions" });
    await actions.hover();
    await expectSurfaceRendered(actions);
    await page.locator(".chat-transcript-work__toggle").click();
    const command = page.locator(".acp-tool-rollup > summary");
    await expect(command).toHaveText(/Ran/);
    await command.click();
    await expect(page.getByLabel("Command line")).toHaveText(/node -e/);
    await expectSurfaceRendered(page.locator(".chat-transcript-work__groups"));
    await page
      .getByRole("button", { name: "More actions", exact: true })
      .click();
    await expect(page.getByRole("menu")).toBeVisible();
    await page.keyboard.press("Escape");
    await page
      .locator(".agent-task-header")
      .getByRole("button", { name: /^Chat actions for / })
      .click();
    await page
      .getByRole("menuitem", { name: /^More chat actions in / })
      .click();
    await page
      .getByRole("menuitem", { name: "Rename chat", exact: true })
      .click();
    await expect(
      page.getByRole("textbox", { name: "New chat name" }),
    ).toBeFocused();
  });
}
