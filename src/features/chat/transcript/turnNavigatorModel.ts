import type { TurnProjection } from "../../../domain/acp";
import { chatTurnText } from "./chatTurnText";

const MAX_TURN_DASHES = 60;
export const DASH_PITCH = 9;
const PROMPT_PREVIEW_CHARS = 120;
const ANSWER_PREVIEW_CHARS = 240;

export function sampleTurnIndices(
  count: number,
  current: number,
  maximum = MAX_TURN_DASHES,
): number[] {
  const limit = Math.max(3, Math.min(MAX_TURN_DASHES, Math.floor(maximum)));
  if (count <= limit) return Array.from({ length: count }, (_, index) => index);
  const selected = new Set(
    Array.from({ length: limit }, (_, sample) =>
      Math.round((sample * (count - 1)) / (limit - 1)),
    ),
  );
  const active = Math.max(0, Math.min(count - 1, current));
  if (!selected.has(active)) {
    let nearest = -1;
    for (const index of selected)
      if (
        index !== 0 &&
        index !== count - 1 &&
        (nearest < 0 || Math.abs(index - active) < Math.abs(nearest - active))
      )
        nearest = index;
    selected.delete(nearest);
    selected.add(active);
  }
  return [...selected].sort((left, right) => left - right);
}

function truncatePreview(value: string, limit: number) {
  return value.length <= limit ? value : value.slice(0, limit - 1) + "…";
}

const prompts = new WeakMap<TurnProjection, string>();

// Avoid Markdown parsing when labeling up to 60 navigator dashes.
export function turnPrompt(turn: TurnProjection, num?: number): string {
  let value = prompts.get(turn);
  if (value === undefined) {
    let text = "";
    for (const item of turn.items) {
      if (
        item.kind === "text" &&
        item.origin === "primary" &&
        item.payload.role === "user"
      ) {
        text +=
          (text ? " " : "") +
          item.payload.text.slice(0, 4 * PROMPT_PREVIEW_CHARS);
        if (text.length > 4 * PROMPT_PREVIEW_CHARS) break;
      }
    }
    value = truncatePreview(
      text.replace(/\s+/gu, " ").trim(),
      PROMPT_PREVIEW_CHARS,
    );
    prompts.set(turn, value);
  }
  return value || `Turn ${num ?? turn.ordinal + 1}`;
}

export function turnAnswerPreview(turn: TurnProjection): string {
  const answer = chatTurnText(turn).find(
    (message) => message.role === "assistant",
  );
  if (!answer) return "";
  let text = "";
  for (const segment of answer.segments) {
    text += (text ? "\n" : "") + (segment.bullet ? "• " : "") + segment.text;
    if (text.length > ANSWER_PREVIEW_CHARS) break;
  }
  return truncatePreview(text, ANSWER_PREVIEW_CHARS);
}
