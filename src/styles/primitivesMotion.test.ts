import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

const read = (path: string) =>
  readFileSync(path, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** The reduced-motion overrides of global.css, as token -> value. */
function reducedMotionTokens() {
  const css = read("src/styles/global.css");
  const start = css.indexOf("@media (prefers-reduced-motion: reduce)");
  const block = css.slice(start, css.indexOf("\n}", start));
  return new Map(
    [...block.matchAll(/(--motion-[\w-]+):\s*([^;]+);/g)].map((match) => [
      match[1],
      match[2].trim(),
    ]),
  );
}

const PRIMITIVES = /menu-popover|tooltip|pill-button|dirty-dialog|splitter/;

it("moves menus, tooltips, pill buttons, dialogs and resizers only on motion tokens that reduced motion zeroes", () => {
  const reduced = reducedMotionTokens();
  const declarations = [
    "src/styles/shared-controls.css",
    "src/styles/shared-dialogs.css",
    "src/ui/tooltip.css",
    "src/workbench/workbench-window-mode.css",
  ].flatMap((path) =>
    [...read(path).matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .filter(([, selector]) => PRIMITIVES.test(selector))
      .flatMap(([, , body]) =>
        [
          ...body.matchAll(
            /(?:^|;)\s*((?:animation|transition)(?:-duration|-delay)?):\s*([^;]+)/g,
          ),
        ].map((match) => match[2]),
      ),
  );
  expect(declarations.length).toBeGreaterThan(5);
  for (const value of declarations) {
    if (value.trim() === "none") continue;
    // A literal time here would keep moving under reduced motion.
    expect(value).not.toMatch(/(^|[\s,(])[\d.]+m?s\b/);
    for (const [, token] of value.matchAll(
      /var\((--motion-(?:duration|delay)[\w-]*)/g,
    ))
      expect(reduced.get(token), token).toBe("0ms");
  }
});
