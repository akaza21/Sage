import type { KeyboardEvent } from "react";
import {
  DEFAULT_EFFORT_DRAFT,
  useChatEffortDraft,
} from "../../app/chatEffortDraft";
import type {
  AcpConfigOption,
  AcpConfigValue,
} from "../../domain/acpSessionConfig";
import {
  flattenChoices,
  selectedConfigChoice,
} from "../../domain/acpSessionConfigControls";
import type { HarnessDefinition } from "../../domain/harness";
import { capitalizeLabel } from "../../domain/text";
import type { DraftEffort } from "./DraftEffortControl";

export interface EffortChoice {
  value: string;
  name: string;
}

export function visibleTabHarnesses(
  harnesses: readonly HarnessDefinition[],
  selectedHarness: HarnessDefinition | null,
): HarnessDefinition[] {
  const available = harnesses.filter((h) => h.installState === "available");
  if (!selectedHarness || available.some((h) => h.id === selectedHarness.id)) {
    return available;
  }
  return [selectedHarness, ...available];
}

export function unavailableSummary(
  harnesses: readonly HarnessDefinition[],
): string {
  const unavailable = harnesses.filter(
    (h) => h.installState === "unavailable",
  ).length;
  const notInstalled = harnesses.filter(
    (h) => h.installState === "notInstalled",
  ).length;
  const installing = harnesses.filter(
    (h) => h.installState === "installing",
  ).length;
  const parts: string[] = [];
  if (unavailable > 0) {
    parts.push(
      `${unavailable} ${unavailable === 1 ? "harness" : "harnesses"} unavailable`,
    );
  }
  if (notInstalled > 0) parts.push(`${notInstalled} not installed`);
  if (installing > 0) parts.push(`${installing} installing`);
  return parts.join(" · ");
}

export function moveHorizontalFocus(
  event: KeyboardEvent<HTMLElement>,
  selector: string,
  verticalKeys = false,
): HTMLElement | null {
  const prevKeys = verticalKeys ? ["ArrowLeft", "ArrowUp"] : ["ArrowLeft"];
  const nextKeys = verticalKeys ? ["ArrowRight", "ArrowDown"] : ["ArrowRight"];
  const isPrev = prevKeys.includes(event.key);
  const isNext = nextKeys.includes(event.key);
  if (!isPrev && !isNext && event.key !== "Home" && event.key !== "End")
    return null;
  const items = Array.from(
    event.currentTarget.querySelectorAll<HTMLElement>(selector),
  );
  if (items.length === 0) return null;
  const index = items.indexOf(
    event.currentTarget.ownerDocument.activeElement as HTMLElement,
  );
  const targetIndex =
    event.key === "Home"
      ? 0
      : event.key === "End"
        ? items.length - 1
        : isNext
          ? (index + 1 + items.length) % items.length
          : (index - 1 + items.length) % items.length;
  const next = items[targetIndex] ?? null;
  if (next) {
    event.preventDefault();
    next.focus();
  }
  return next;
}

export function resolveEffortControls({
  effortOption,
  draftEffort,
  storedDraft,
  disabled,
  onSetOption,
}: {
  effortOption: AcpConfigOption | undefined;
  draftEffort: DraftEffort | undefined;
  storedDraft: ReturnType<typeof useChatEffortDraft.getState>["draft"];
  disabled: boolean;
  onSetOption?: (configId: string, value: AcpConfigValue) => Promise<unknown>;
}): {
  choices: EffortChoice[];
  currentValue: string | null;
  onPick: (value: string) => void;
} {
  const selectEffort = selectedConfigChoice(effortOption)
    ? (effortOption as Extract<AcpConfigOption, { type: "select" }>)
    : null;
  if (selectEffort) {
    return {
      choices: flattenChoices(selectEffort),
      currentValue: selectEffort.currentValue,
      onPick: (value) => {
        if (!disabled && value !== selectEffort.currentValue) {
          void onSetOption?.(selectEffort.id, { value });
        }
      },
    };
  }
  if (draftEffort) {
    const { chatId, bindingId, modelId } = draftEffort;
    const held = draftEffort.onChange
      ? draftEffort.value
      : chatId &&
          storedDraft?.chatId === chatId &&
          storedDraft.bindingId === bindingId &&
          storedDraft.modelId === modelId
        ? storedDraft.effort
        : undefined;
    const current = held || DEFAULT_EFFORT_DRAFT;
    const listed = [DEFAULT_EFFORT_DRAFT, ...draftEffort.levels];
    const values = listed.includes(current) ? listed : [...listed, current];
    return {
      choices: values.map((value) => ({ value, name: capitalizeLabel(value) })),
      currentValue: current,
      onPick: (value) => {
        if (disabled || value === current) return;
        if (draftEffort.onChange) draftEffort.onChange(value);
        else if (chatId) {
          useChatEffortDraft.setState({
            draft: { chatId, bindingId, modelId, effort: value },
          });
        }
      },
    };
  }
  return { choices: [], currentValue: null, onPick: () => {} };
}
