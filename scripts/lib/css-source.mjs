// Shared CSS source helpers for the css-*-policy scripts: comment and string
// masking that keeps every offset and newline, line lookup, and reading a
// file list. Masked text has the same UTF-16 length as its source, so a match
// offset in masked text is the same offset in the source.

import { readFile } from "node:fs/promises";
import path from "node:path";

function blank(text) {
  return text.replace(/[^\n\r]/gu, " ");
}

/** Blanks comments so they cannot hold a rule, keeping newlines. An
 * unterminated comment runs to the end of the source. */
export function maskCssComments(source) {
  return source.replace(/\/\*[\s\S]*?(?:\*\/|$)/gu, blank);
}

/**
 * Blanks comments and quoted strings (including their quotes) so neither can
 * hold a declaration, selector, or custom property name. Returns the masked
 * text and, when the source ends inside one, the unterminated construct and
 * its start offset.
 */
export function maskCssCommentsAndStrings(source) {
  const characters = source.split("");
  let state = "code";
  let quote = "";
  let constructStart = 0;
  for (let index = 0; index < characters.length; index += 1) {
    const character = characters[index];
    const next = characters[index + 1];
    if (state === "comment") {
      if (character === "*" && next === "/") {
        characters[index] = " ";
        characters[index + 1] = " ";
        index += 1;
        state = "code";
      } else if (character !== "\n" && character !== "\r") {
        characters[index] = " ";
      }
      continue;
    }
    if (state === "string") {
      if (character === "\\" && next !== undefined) {
        characters[index] = " ";
        if (next !== "\n" && next !== "\r") characters[index + 1] = " ";
        index += 1;
      } else if (character === quote) {
        characters[index] = " ";
        state = "code";
      } else if (character !== "\n" && character !== "\r") {
        characters[index] = " ";
      }
      continue;
    }
    if (character === "/" && next === "*") {
      constructStart = index;
      characters[index] = " ";
      characters[index + 1] = " ";
      index += 1;
      state = "comment";
    } else if (character === '"' || character === "'") {
      constructStart = index;
      quote = character;
      characters[index] = " ";
      state = "string";
    }
  }
  return {
    masked: characters.join(""),
    unterminated:
      state === "code" ? null : { kind: state, start: constructStart },
  };
}

/** 1-based line of `offset` in `source`. */
export function lineAt(source, offset) {
  let line = 1;
  for (let index = 0; index < offset; index += 1) {
    if (source[index] === "\n") line += 1;
  }
  return line;
}

/** Returns an O(log n) `offset -> 1-based line` lookup for repeated use. */
export function lineLocator(source) {
  const starts = [0];
  for (let index = 0; index < source.length; index += 1) {
    if (source[index] === "\n") starts.push(index + 1);
  }
  return (offset) => {
    let low = 0;
    let high = starts.length;
    while (low + 1 < high) {
      const middle = Math.floor((low + high) / 2);
      if (starts[middle] <= offset) low = middle;
      else high = middle;
    }
    return low + 1;
  };
}

export function posixPath(relativePath) {
  return relativePath.split(path.sep).join("/");
}

/** Reads files below `root` as `{ relativePath, source }` with `/` paths. */
export async function readSourceFiles(root, relativeFiles) {
  return Promise.all(
    relativeFiles.map(async (relativePath) => ({
      relativePath: posixPath(relativePath),
      source: await readFile(path.join(root, relativePath), "utf8"),
    })),
  );
}
