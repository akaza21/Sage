import assert from "node:assert/strict";
import test from "node:test";

import {
  lineAt,
  lineLocator,
  maskCssComments,
  maskCssCommentsAndStrings,
} from "./lib/css-source.mjs";

test("maskCssComments blanks comments and keeps offsets and newlines", () => {
  const source =
    'a { color: red; } /* b {\n color: blue } */ c { content: "/*" }';
  const masked = maskCssComments(source);
  assert.equal(masked.length, source.length);
  assert.equal(masked.split("\n").length, 2);
  assert.doesNotMatch(masked, /blue/u);
  // Strings are left alone; a "/*" inside one still opens a comment here.
  assert.match(masked, /^a \{ color: red; \}/u);
});

test("maskCssCommentsAndStrings blanks strings, escapes, and astral text in place", () => {
  const source = [
    '.a::before { content: "x\\"; color: red"; }',
    "/* 🎨 color: blue */ .b { color: green; }",
  ].join("\n");
  const { masked, unterminated } = maskCssCommentsAndStrings(source);
  assert.equal(unterminated, null);
  assert.equal(masked.length, source.length);
  assert.doesNotMatch(masked, /red|blue/u);
  // Offsets agree with the source after an astral character in a comment.
  assert.equal(masked.indexOf("green"), source.indexOf("green"));
});

test("maskCssCommentsAndStrings reports where an unterminated construct starts", () => {
  assert.deepEqual(
    maskCssCommentsAndStrings('a { }\nb { content: "open; }').unterminated,
    { kind: "string", start: 19 },
  );
  assert.deepEqual(
    maskCssCommentsAndStrings("a { }\n/* never closed").unterminated,
    { kind: "comment", start: 6 },
  );
});

test("lineAt and lineLocator agree on every offset", () => {
  const source = "a\n\nbc\nd";
  const locate = lineLocator(source);
  for (let offset = 0; offset <= source.length; offset += 1) {
    assert.equal(locate(offset), lineAt(source, offset), `offset ${offset}`);
  }
  assert.equal(lineAt(source, source.indexOf("d")), 4);
});
