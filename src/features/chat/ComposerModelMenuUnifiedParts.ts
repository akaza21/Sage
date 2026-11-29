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
import type { DraftEffort } from "./DraftEffortControl";

const isVisibleHarness = (h: HarnessDefinition) =>
  h.source !== "development" ||
  import.meta.env.MODE === "test" ||
  import.meta.env.MODE === "ui-fixture";

export interface EffortChoice {
  value: string;
  name: string;
}

export function visibleTabHarnesses(
  harnesses: readonly HarnessDefinition[],
  selectedHarness: HarnessDefinition | null,
): HarnessDefinition[] {
  const ok = harnesses
    .filter((h) => h.installState === "available" && isVisibleHarness(h))
    .sort((a, b) => a.name.localeCompare(b.name));
  return !selectedHarness ||
    !isVisibleHarness(selectedHarness) ||
    ok.some((h) => h.id === selectedHarness.id)
    ? ok
    : [selectedHarness, ...ok];
}

export function unavailableSummary(
  harnesses: readonly HarnessDefinition[],
): string {
  let u = 0,
    n = 0,
    i = 0;
  for (const h of harnesses) {
    if (!isVisibleHarness(h)) continue;
    if (h.installState === "unavailable") u += 1;
    else if (h.installState === "notInstalled") n += 1;
    else if (h.installState === "installing") i += 1;
  }
  return [
    u && `${u} harness${u === 1 ? "" : "es"} unavailable`,
    n && `${n} not installed`,
    i && `${i} installing`,
  ]
    .filter(Boolean)
    .join(" · ");
}

export function moveHorizontalFocus(
  event: KeyboardEvent<HTMLElement>,
  selector: string,
  verticalKeys = false,
): HTMLElement | null {
  const { key } = event;
  const isPrev = key === "ArrowLeft" || (verticalKeys && key === "ArrowUp");
  const isNext = key === "ArrowRight" || (verticalKeys && key === "ArrowDown");
  if (!isPrev && !isNext && key !== "Home" && key !== "End") return null;
  const items = [
    ...event.currentTarget.querySelectorAll<HTMLElement>(selector),
  ];
  const n = items.length;
  if (!n) return null;
  const i = items.indexOf(
    event.currentTarget.ownerDocument.activeElement as HTMLElement,
  );
  const next =
    items[
      key === "Home"
        ? 0
        : key === "End"
          ? n - 1
          : (i + (isNext ? 1 : -1) + n) % n
    ] ?? null;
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
  if (selectedConfigChoice(effortOption)) {
    const opt = effortOption as Extract<AcpConfigOption, { type: "select" }>;
    return {
      choices: flattenChoices(opt),
      currentValue: opt.currentValue,
      onPick: (v) =>
        !disabled &&
        v !== opt.currentValue &&
        void onSetOption?.(opt.id, { value: v }),
    };
  }
  if (!draftEffort)
    return { choices: [], currentValue: null, onPick: () => {} };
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
  return {
    choices: (listed.includes(current) ? listed : [...listed, current]).map(
      (value) => ({ value, name: value }),
    ),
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
