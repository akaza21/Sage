import { createHash, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import {
  addFakeAgent,
  expect,
  openSage,
  startChat,
  switchMode,
  test,
  type Page,
} from "./support/fixtures";

// The packaged app runs under tauri.conf.json's CSP as Tauri serves it: every
// `<style>` gets a fresh nonce that is added to style-src, which makes the
// browser ignore 'unsafe-inline'. Styles a library injects at runtime then
// need that nonce, or they are refused and CodeMirror and xterm lose their
// layout styles (a fixed bug: misaligned gutters and non-breaking spaces in
// typed text).
const csp = (
  JSON.parse(
    readFileSync(
      new URL("../../src-tauri/tauri.conf.json", import.meta.url),
      "utf8",
    ),
  ) as { app: { security: { csp: Record<string, string> } } }
).app.security.csp;

const NBSP = " ";

async function serveUnderPackagedCsp(page: Page) {
  const nonce = BigInt(`0x${randomBytes(8).toString("hex")}`).toString();
  await page.route("**/src/devBridge/bridge.html*", async (route) => {
    const response = await route.fetch();
    const scriptHashes: string[] = [];
    const html = (await response.text())
      .replace(/<style(?![^>]*\snonce=)/gu, `<style nonce="${nonce}"`)
      .replace(
        /<script(?![^>]*\ssrc=)[^>]*>([\s\S]*?)<\/script>/gu,
        (script, body: string) => {
          const digest = createHash("sha256").update(body).digest("base64");
          scriptHashes.push(`'sha256-${digest}'`);
          return script;
        },
      )
      // Vite's documented way to give its injected CSS modules the nonce;
      // packaged builds link their CSS instead.
      .replace(
        "<head>",
        `<head><meta property="csp-nonce" nonce="${nonce}" />`,
      );
    const directives = { ...csp };
    directives["style-src"] += ` 'nonce-${nonce}'`;
    directives["script-src"] += ` ${scriptHashes.join(" ")}`;
    // Vite's HMR socket and the dev bridge's socket; neither carries styles.
    directives["connect-src"] += " ws://127.0.0.1:*";
    await route.fulfill({
      response,
      body: html,
      headers: {
        ...response.headers(),
        "content-security-policy": Object.entries(directives)
          .map(([name, sources]) => `${name} ${sources}`)
          .join("; "),
      },
    });
  });
  await page.addInitScript(() => {
    const refused: string[] = [];
    (window as unknown as { refusedStyles: string[] }).refusedStyles = refused;
    document.addEventListener("securitypolicyviolation", (event) => {
      if (event.effectiveDirective.startsWith("style-src"))
        refused.push(`${event.effectiveDirective} ${event.sourceFile}`);
    });
  });
}

test("the editor and terminal keep their styles under the packaged CSP", async ({
  page,
  backend,
}) => {
  void backend;
  await serveUnderPackagedCsp(page);
  await openSage(page);
  // The terminal belongs to a chat.
  await addFakeAgent(page, "custom-acp-plain");
  await startChat(page, "Open a terminal");
  await expect(
    page.getByText("Synthetic replay: a plain turn from your own ACP agent."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Toggle terminal" }).click();
  await expect(page.locator(".xterm-rows")).toBeVisible();
  await switchMode(page, "Editor");
  const tree = page.getByRole("tree", { name: "Project files" });
  await tree.getByRole("treeitem", { name: "Toggle folder src" }).click();
  await tree
    .getByRole("treeitem", { name: "Open file src/example.ts" })
    .click();

  const editor = page.locator(".cm-editor");
  const firstLine = editor.locator(".cm-line").first();
  const firstNumber = editor
    .locator(".cm-lineNumbers .cm-gutterElement")
    .filter({ hasText: /^1$/u });
  await expect(firstLine).toBeVisible();
  await expect(firstNumber).toBeVisible();
  const lineTop = (await firstLine.boundingBox())!.y;
  const numberTop = (await firstNumber.boundingBox())!.y;
  expect(Math.abs(lineTop - numberTop)).toBeLessThanOrEqual(1);

  await editor.locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.press("Enter");
  await page.keyboard.type("let typed = 1;");
  const typed = editor.locator(".cm-line").filter({ hasText: "typed" });
  await expect(typed).toHaveCount(1);
  const text = await typed.evaluate((line) => line.textContent ?? "");
  expect(text.includes(NBSP)).toBe(false);
  expect(text.trim()).toBe("let typed = 1;");

  expect(
    await page.evaluate(
      () => (window as unknown as { refusedStyles: string[] }).refusedStyles,
    ),
  ).toEqual([]);
});
