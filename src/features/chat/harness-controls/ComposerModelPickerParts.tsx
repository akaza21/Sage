import { Fragment, useMemo, type KeyboardEvent } from "react";
import {
  DEFAULT_EFFORT_DRAFT,
  useChatEffortDraft,
} from "../../../app/chat/chatEffortDraft";
import {
  cachedHarnessModels,
  harnessModelIdentity,
} from "../../../app/harnessModelCache";
import type {
  AcpConfigOption,
  AcpConfigValue,
} from "../../../domain/acp/acpSessionConfig";
import {
  flattenChoices,
  selectedConfigChoice,
} from "../../../domain/acp/acpSessionConfigControls";
import type { HarnessDefinition } from "../../../domain/harness";
import { formatModelDisplayName } from "../../../domain/modelDisplayName";
import { capitalizeLabel } from "../../../domain/text";
import { lucideIcon } from "../../../ui/leanIconCore";
import { Check } from "../../../ui/leanIcons";
import { PickerLogo } from "../../../ui/PickerLogo";
import {
  PickerOption,
  type SearchablePickerOption,
} from "../../../ui/PickerOption";
import type { ComposerModelChoice, DraftEffort } from "./ComposerEffortControl";
import { toggleModelStarred, useStarredModelIds } from "./starredModelsStore";

export const MAX_VISIBLE_MODELS = 200;

export const StarIcon = lucideIcon("star", [
  "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01z",
]);

export const isVisibleHarness = (h: HarnessDefinition) =>
  h.source !== "development" ||
  import.meta.env.MODE === "test" ||
  import.meta.env.MODE === "ui-fixture";

interface StarredModelEntry {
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
    const bindingKey = harness.bindingId ?? harness.id;
    const ids =
      allStarred[bindingKey] ??
      (harness.id !== bindingKey ? allStarred[harness.id] : undefined);
    if (!ids?.length) continue;
    const known =
      harness.id === selectedHarnessId
        ? currentChoices
        : (cachedHarnessModels(harnessModelIdentity(harness)) ?? []);
    for (const modelId of ids) {
      const name = known.find((m) => m.id === modelId)?.name ?? modelId;
      entries.push({
        harness,
        bindingKey,
        modelId,
        label: formatModelDisplayName(name),
      });
    }
  }
  return entries;
}

export function visibleTabHarnesses(
  harnesses: readonly HarnessDefinition[],
  selected: HarnessDefinition | null,
): HarnessDefinition[] {
  const ok = harnesses
    .filter((h) => h.installState === "available" && isVisibleHarness(h))
    .sort((a, b) => a.name.localeCompare(b.name));
  return !selected ||
    !isVisibleHarness(selected) ||
    ok.some((h) => h.id === selected.id)
    ? ok
    : [selected, ...ok];
}

export function moveHorizontalFocus(
  event: KeyboardEvent<HTMLElement>,
  selector: string,
  verticalKeys = false,
): HTMLElement | null {
  const { key } = event;
  const prev = key === "ArrowLeft" || (verticalKeys && key === "ArrowUp");
  const nextKey = key === "ArrowRight" || (verticalKeys && key === "ArrowDown");
  if (!prev && !nextKey && key !== "Home" && key !== "End") return null;
  const items = [
    ...event.currentTarget.querySelectorAll<HTMLElement>(selector),
  ];
  if (!items.length) return null;
  const idx = items.indexOf(document.activeElement as HTMLElement);
  const target =
    key === "Home"
      ? items[0]
      : key === "End"
        ? items[items.length - 1]
        : items[(idx + (nextKey ? 1 : -1) + items.length) % items.length];
  if (target) {
    event.preventDefault();
    target.focus();
  }
  return target ?? null;
}

export function UnifiedEffortSection(p: {
  panelId: string;
  effortOption?: AcpConfigOption;
  draftEffort?: DraftEffort;
  onSetOption?: (configId: string, value: AcpConfigValue) => Promise<unknown>;
  disabled: boolean;
}) {
  const stored = useChatEffortDraft((s) => s.draft);
  let choices: { value: string; name: string }[] = [];
  let current: string | null = null;
  let onPick = (_v: string) => {};
  if (selectedConfigChoice(p.effortOption)) {
    const opt = p.effortOption as Extract<AcpConfigOption, { type: "select" }>;
    choices = flattenChoices(opt);
    current = opt.currentValue;
    onPick = (v) =>
      !p.disabled &&
      v !== current &&
      void p.onSetOption?.(opt.id, { value: v });
  } else if (p.draftEffort) {
    const d = p.draftEffort;
    const match =
      d.chatId &&
      stored?.chatId === d.chatId &&
      stored.bindingId === d.bindingId &&
      stored.modelId === d.modelId;
    current =
      (d.onChange ? d.value : match ? stored.effort : undefined) ||
      DEFAULT_EFFORT_DRAFT;
    const listed = [DEFAULT_EFFORT_DRAFT, ...d.levels];
    if (!listed.includes(current)) listed.push(current);
    choices = listed.map((v) => ({
      value: v,
      name: v === "xhigh" ? "Extra" : v,
    }));
    onPick = (effort) => {
      if (p.disabled || effort === current) return;
      if (d.onChange) d.onChange(effort);
      else if (d.chatId)
        useChatEffortDraft.setState({
          draft: {
            chatId: d.chatId,
            bindingId: d.bindingId,
            modelId: d.modelId,
            effort,
          },
        });
    };
  }
  if (!choices.length) return null;
  return (
    <div className="composer-unified__effort">
      <span
        className="composer-unified__effort-label"
        id={`${p.panelId}-effort-label`}
      >
        Thinking effort
      </span>
      <div
        className="composer-unified__effort-pills"
        role="radiogroup"
        aria-labelledby={`${p.panelId}-effort-label`}
        onKeyDown={(e) => {
          const val = moveHorizontalFocus(
            e,
            '[role="radio"]:not(:disabled)',
            true,
          )?.dataset.effortValue;
          if (val) onPick(val);
        }}
      >
        {choices.map((c) => (
          <button
            key={c.value}
            type="button"
            role="radio"
            aria-checked={c.value === current}
            data-effort-value={c.value}
            tabIndex={c.value === current ? 0 : -1}
            disabled={p.disabled}
            className="composer-unified__effort-pill"
            onClick={() => onPick(c.value)}
          >
            {capitalizeLabel(c.name)}
          </button>
        ))}
      </div>
    </div>
  );
}

function StarToggle(p: {
  label: string;
  starred: boolean;
  bindingKey: string;
  modelId: string;
}) {
  return (
    <button
      type="button"
      tabIndex={-1}
      className="composer-model-picker__star"
      aria-label={`${p.starred ? "Unstar" : "Star"} ${p.label}`}
      aria-pressed={p.starred}
      onClick={(e) => {
        e.stopPropagation();
        toggleModelStarred(p.bindingKey, p.modelId);
      }}
    >
      <StarIcon size={13} aria-hidden="true" />
    </button>
  );
}

export function ChatModelPicker(p: {
  listboxId: string;
  bindingId?: string | null;
  models: readonly ComposerModelChoice[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (modelId: string) => void;
  showTitle?: boolean;
}) {
  const showTitle = p.showTitle ?? true;
  const starKey = p.bindingId ?? "default";
  const starredIds = useStarredModelIds(starKey);
  const visible = p.models.slice(0, MAX_VISIBLE_MODELS);

  const groups = useMemo(() => {
    const counts: Record<string, number> = {};
    const items = p.models.slice(0, MAX_VISIBLE_MODELS).map((m) => {
      const label = formatModelDisplayName(m.name);
      counts[label] = (counts[label] ?? 0) + 1;
      return [m, label] as const;
    });
    const map = new Map<string, SearchablePickerOption[]>();
    const starred: SearchablePickerOption[] = [];
    for (const [m, label] of items) {
      const dup = counts[label]! > 1;
      const opt: SearchablePickerOption = {
        id: m.id,
        label,
        subtitle: dup ? m.id : undefined,
        accessibleLabel: dup ? `${label} (${m.id})` : undefined,
      };
      if (starredIds.includes(m.id)) starred.push(opt);
      else
        (
          map.get(m.group ?? "") ??
          map.set(m.group ?? "", []).get(m.group ?? "")!
        ).push(opt);
    }
    return starred.length ? new Map([["Starred", starred], ...map]) : map;
  }, [p.models, starredIds]);

  const tabStop = visible.some((m) => m.id === p.selectedId)
    ? p.selectedId
    : visible[0]?.id;
  return (
    <>
      {showTitle ? (
        <p id={`${p.listboxId}-t`} className="composer-model-picker__title">
          Select model
        </p>
      ) : null}
      <div
        className="composer-model-picker__list"
        role="listbox"
        id={p.listboxId}
        aria-labelledby={showTitle ? `${p.listboxId}-t` : undefined}
        aria-label={showTitle ? undefined : "Select model"}
      >
        {Array.from(groups, ([group, choices]) => {
          const options = choices.map((c) => (
            <div key={c.id} className="composer-model-picker__row">
              <PickerOption
                id={`${p.listboxId}-${encodeURIComponent(c.id)}`}
                candidate={c}
                active={false}
                selected={c.id === p.selectedId}
                tabIndex={c.id === tabStop ? 0 : -1}
                showSelectedCheck
                disabled={p.disabled}
                onSelect={p.onSelect}
              />
              <StarToggle
                label={c.label}
                starred={starredIds.includes(c.id)}
                bindingKey={starKey}
                modelId={c.id}
              />
            </div>
          ));
          return group ? (
            <div key={group} role="group" aria-label={group}>
              <p className="menu-group-label" aria-hidden="true">
                {group}
              </p>
              {options}
            </div>
          ) : (
            <Fragment key="">{options}</Fragment>
          );
        })}
      </div>
      {p.models.length > MAX_VISIBLE_MODELS ? (
        <p className="menu-empty" role="status">
          Showing first {MAX_VISIBLE_MODELS} models
        </p>
      ) : null}
    </>
  );
}

/** Cross-harness starred model quick picker inside the unified composer menu. */
export function ComposerStarredModelsList(p: {
  panelId: string;
  entries: readonly StarredModelEntry[];
  hasAnyStarred: boolean;
  selectedHarnessId: string | null;
  selectedModelId: string | null;
  disabled: boolean;
  onSelectHarness: (harnessId: string, modelId?: string | null) => void;
  onSelectModel: (modelId: string) => void;
  onDismiss: () => void;
}) {
  if (p.entries.length === 0) {
    return (
      <p className="menu-empty">
        {p.hasAnyStarred
          ? "No matching starred models"
          : "Star models from any harness for quick switching"}
      </p>
    );
  }
  return (
    <div
      className="composer-model-picker__list"
      role="listbox"
      id={p.panelId}
      aria-label="Starred models"
    >
      {p.entries.map((entry) => {
        const isSelected =
          entry.harness.id === p.selectedHarnessId &&
          entry.modelId === p.selectedModelId;
        return (
          <div
            key={`${entry.harness.id}:${entry.modelId}`}
            className="composer-model-picker__row"
          >
            <button
              type="button"
              role="option"
              aria-selected={isSelected}
              className="menu-item searchable-picker__option"
              disabled={p.disabled}
              onClick={() => {
                if (entry.harness.id === p.selectedHarnessId) {
                  p.onSelectModel(entry.modelId);
                } else {
                  p.onSelectHarness(entry.harness.id, entry.modelId);
                  p.onDismiss();
                }
              }}
            >
              <PickerLogo icon={entry.harness.brand ?? "generic"} />
              <span className="searchable-picker__option-copy">
                <span className="searchable-picker__label">{entry.label}</span>
                <span className="searchable-picker__subtitle">
                  {entry.harness.name}
                </span>
              </span>
              {isSelected ? (
                <Check
                  size={14}
                  className="searchable-picker__check"
                  aria-hidden="true"
                />
              ) : null}
            </button>
            <StarToggle
              label={entry.label}
              starred
              bindingKey={entry.bindingKey}
              modelId={entry.modelId}
            />
          </div>
        );
      })}
    </div>
  );
}
