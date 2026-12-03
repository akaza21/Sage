import { readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { expect, it } from "vitest";

const SRC_ROOT = resolve(process.cwd(), "src");

function walkCssFiles(dir: string, out: string[] = []): string[] {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) walkCssFiles(full, out);
    else if (entry.name.endsWith(".css")) out.push(full);
  }
  return out;
}

function isZeroLength(token: string): boolean {
  const value = token.trim();
  return (
    value === "0" ||
    value === "0px" ||
    value === "0rem" ||
    value === "var(--radius-none)"
  );
}

/**
 * Checks whether a CSS declaration block has a non-zero start/left border-radius.
 */
function hasNonZeroStartRadius(decls: Map<string, string>): boolean {
  let topLeft = false;
  let bottomLeft = false;
  const shorthand = decls.get("border-radius");
  if (shorthand) {
    const horizontal = shorthand.split("/")[0]!.trim().split(/\s+/);
    if (horizontal.length === 1) {
      const nonZero = !isZeroLength(horizontal[0]!);
      topLeft = nonZero;
      bottomLeft = nonZero;
    } else if (horizontal.length === 2 || horizontal.length === 3) {
      topLeft = !isZeroLength(horizontal[0]!);
      bottomLeft = !isZeroLength(horizontal[1]!);
    } else if (horizontal.length >= 4) {
      topLeft = !isZeroLength(horizontal[0]!);
      bottomLeft = !isZeroLength(horizontal[3]!);
    }
  }
  for (const prop of ["border-top-left-radius", "border-start-start-radius"]) {
    const val = decls.get(prop);
    if (val !== undefined) topLeft = !isZeroLength(val);
  }
  for (const prop of ["border-bottom-left-radius", "border-end-start-radius"]) {
    const val = decls.get(prop);
    if (val !== undefined) bottomLeft = !isZeroLength(val);
  }
  return topLeft || bottomLeft;
}

function accentStartBorderPx(decls: Map<string, string>): number {
  const raw = decls.get("border-left") ?? decls.get("border-inline-start");
  if (!raw) return 0;
  const match = /(?:^|\s)(\d+(?:\.\d+)?)px(?:\s|$)/.exec(raw);
  return match ? Number(match[1]) : 0;
}

function hasFullBorder(decls: Map<string, string>): boolean {
  const full = decls.get("border");
  if (!full) return false;
  const trimmed = full.trim();
  return trimmed !== "0" && trimmed !== "none";
}

function extractDeclarationBlocks(
  css: string,
): Array<{ selector: string; decls: Map<string, string> }> {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const results: Array<{ selector: string; decls: Map<string, string> }> = [];
  const stack: Array<{ selector: string; body: string }> = [];
  let token = "";
  for (let i = 0; i < stripped.length; i += 1) {
    const ch = stripped[i]!;
    if (ch === "{") {
      stack.push({ selector: token.trim(), body: "" });
      token = "";
    } else if (ch === "}") {
      const top = stack.pop();
      if (!top) continue;
      const body = (top.body + token).trim();
      token = "";
      if (!top.selector.startsWith("@") && body.includes(":")) {
        const decls = new Map<string, string>();
        for (const piece of body.split(";")) {
          const colon = piece.indexOf(":");
          if (colon <= 0) continue;
          const prop = piece.slice(0, colon).trim().toLowerCase();
          const val = piece.slice(colon + 1).trim();
          if (prop && val) decls.set(prop, val);
        }
        results.push({ selector: top.selector.replace(/\s+/g, " "), decls });
      }
    } else {
      token += ch;
    }
  }
  return results;
}

it("never combines a >=2px single-side start accent border with a non-zero start border-radius", () => {
  const violations: string[] = [];
  for (const file of walkCssFiles(SRC_ROOT)) {
    const css = readFileSync(file, "utf8");
    for (const { selector, decls } of extractDeclarationBlocks(css)) {
      if (accentStartBorderPx(decls) < 2) continue;
      if (hasFullBorder(decls)) continue;
      if (hasNonZeroStartRadius(decls)) {
        violations.push(`${relative(SRC_ROOT, file)}: ${selector}`);
      }
    }
  }
  expect(violations).toEqual([]);
});
