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
import {
  cachedHarnessModels,
  harnessModelIdentity,
} from "../../app/harnessModelCache";
import {
  harnessUnavailableReason,
  type HarnessDefinition,
} from "../../domain/harness";
import type { ComposerModelChoice } from "./ChatModelPicker";
import { formatModelDisplayName } from "../../domain/modelDisplayName";
import type { DraftEffort } from "./DraftEffortControl";

const isVisibleHarness = (h: HarnessDefinition) =>
  h.source !== "development" ||
  import.meta.env.MODE === "test" ||
  import.meta.env.MODE === "ui-fixture";

export interface EffortChoice {
  value: string;
  name: string;
}

export interface StarredModelEntry {
  harness: HarnessDefinition;
  bindingKey: string;
  modelId: string;
  label: string;
}

export function collectStarredEntries(
  tabs: readonly HarnessDefinition[],
  selectedHarnessId: string | null,
  currentChoices: readonly ComposerModelChoice[],
  allStarred: Readonly<Record<string, string[]>>,
): StarredModelEntry[] {
  const entries: StarredModelEntry[] = [];
  for (const harness of tabs) {
    const key = harness.bindingId ?? harness.id;
    const ids =
      allStarred[key] ??
      (harness.id !== key ? allStarred[harness.id] : undefined);
    if (!ids?.length) continue;
    const known =
      harness.id === selectedHarnessId
        ? currentChoices
        : (cachedHarnessModels(harnessModelIdentity(harness)) ?? []);
    for (const modelId of ids) {
      entries.push({
        harness,
        bindingKey: key,
        modelId,
        label: formatModelDisplayName(
          known.find((m) => m.id === modelId)?.name ?? modelId,
        ),
      });
    }
  }
  return entries;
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
  const c = (st: string) =>
    harnesses.filter((h) => isVisibleHarness(h) && h.installState === st)
      .length;
  const u = c("unavailable"),
    n = c("notInstalled"),
    i = c("installing");
  return [
    u && `${u} harness${u === 1 ? "" : "es"} unavailable`,
    n && `${n} not installed`,
    i && `${i} installing`,
  ]
    .filter(Boolean)
    .join(" · ");
}

export function emptyModelsMessage(h: HarnessDefinition | null): string {
  if (!h) return "No models available for this harness";
  const st = h.installState;
  return st === "unavailable"
    ? harnessUnavailableReason(h.unavailableReason, h.name)
    : st === "notInstalled"
      ? `${h.name} isn't installed`
      : st === "installing"
        ? `Installing ${h.name}…`
        : st === "detecting"
          ? `Checking ${h.name}…`
          : h.accountModelDiscovery
            ? `No configured provider models available for ${h.name}`
            : "Models load when the chat starts";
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
  const i = items.indexOf(document.activeElement as HTMLElement);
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
      (value) => ({ value, name: value === "xhigh" ? "Extra" : value }),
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
