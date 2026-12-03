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
import { composerModelName } from "./composerModelName";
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
    const nameById = new Map(known.map((m) => [m.id, m.name]));
    for (const modelId of ids) {
      entries.push({
        harness,
        bindingKey: key,
        modelId,
        label: composerModelName(nameById.get(modelId) ?? modelId),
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

export function emptyModelsMessage(harness: HarnessDefinition | null): string {
  if (!harness) return "No models available for this harness";
  if (harness.installState === "notInstalled")
    return `${harness.name} isn't installed`;
  if (harness.installState === "installing")
    return `Installing ${harness.name}…`;
  if (harness.installState === "detecting") return `Checking ${harness.name}…`;
  if (harness.installState === "unavailable")
    return harnessUnavailableReason(harness.unavailableReason, harness.name);
  return harness.accountModelDiscovery
    ? `No configured provider models available for ${harness.name}`
    : "No models available for this harness";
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
