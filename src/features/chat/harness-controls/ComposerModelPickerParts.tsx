import { Fragment, useMemo, type KeyboardEvent } from "react";
import {
  DEFAULT_EFFORT_DRAFT,
  useChatEffortDraft,
} from "../state/chatEffortDraft";
import { cachedHarnessModels, harnessModelIdentity } from "../../harness";
import type { AcpConfigOption } from "../../../domain/acp/acpSessionConfig";
import {
  flattenChoices,
  selectedConfigChoice,
} from "../../../domain/acp/acpSessionConfigControls";
import type { HarnessDefinition } from "../../../domain/harness";
import { formatModelDisplayName } from "../../../domain/modelDisplayName";
import { capitalizeLabel } from "../../../domain/text";
import { lucideIcon } from "../../../ui/leanIconCore";
import {
  PickerOption,
  type SearchablePickerOption,
} from "../../../ui/PickerOption";
import type {
  ComposerModelChoice,
  ComposerModelMenuProps,
  UnifiedHarnessPickerProps,
} from "../composer/chatComposerRegionProps";
import { toggleModelStarred, useAllStarredModels } from "./starredModelsStore";

export const MAX_VISIBLE_MODELS = 200;

export const StarIcon = lucideIcon("star", [
  "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01z",
]);

export function moveHorizontalFocus(
  e: KeyboardEvent<HTMLElement>,
  selector: string,
  v = false,
): HTMLElement | null {
  const { key } = e;
  const dir =
    key === "ArrowLeft" || (v && key === "ArrowUp")
      ? -1
      : key === "ArrowRight" || (v && key === "ArrowDown")
        ? 1
        : 0;
  if (!dir && key !== "Home" && key !== "End") return null;
  const items = [...e.currentTarget.querySelectorAll<HTMLElement>(selector)];
  const n = items.length;
  const t =
    items[
      key === "Home"
        ? 0
        : key === "End"
          ? n - 1
          : (items.indexOf(document.activeElement as HTMLElement) + dir + n) % n
    ];
  if (t) {
    e.preventDefault();
    t.focus();
  }
  return t ?? null;
}

const effortChipLabel = (value: string, name = value) =>
  value.trim().toLowerCase() === "xhigh" ||
  name.trim().toLowerCase() === "xhigh"
    ? "Extra"
    : capitalizeLabel(name);

export function UnifiedEffortSection({
  menu,
}: {
  menu: ComposerModelMenuProps;
}) {
  const {
    panelId,
    effortOption,
    draftEffort: d,
    onSetOption,
    effortDisabled,
    disabled: d0,
    pending,
  } = menu;
  const disabled = (effortDisabled ?? d0) || !!pending;
  const stored = useChatEffortDraft((s) => s.draft);
  const opt = selectedConfigChoice(effortOption)
    ? (effortOption as Extract<AcpConfigOption, { type: "select" }>)
    : null;
  if (!opt && !d) return null;
  let current: string;
  let choices: { value: string; name: string }[];
  let pick: (v: string) => void;
  if (opt) {
    current = opt.currentValue;
    choices = flattenChoices(opt);
    pick = (value) =>
      !disabled && value !== current && void onSetOption?.(opt.id, { value });
  } else {
    const { chatId, bindingId, modelId, levels, value, onChange } = d!;
    const hit =
      chatId &&
      stored?.chatId === chatId &&
      stored.bindingId === bindingId &&
      stored.modelId === modelId;
    current =
      (onChange ? value : hit ? stored.effort : "") || DEFAULT_EFFORT_DRAFT;
    choices = [...new Set([DEFAULT_EFFORT_DRAFT, ...levels, current])].map(
      (v) => ({ value: v, name: v }),
    );
    pick = (effort) => {
      if (disabled || effort === current) return;
      if (onChange) onChange(effort);
      else if (chatId)
        useChatEffortDraft.setState({
          draft: { chatId, bindingId, modelId, effort },
        });
    };
  }
  if (!choices.length) return null;
  return (
    <div className="composer-unified__effort">
      <span
        className="composer-unified__effort-label"
        id={`${panelId}-effort-label`}
      >
        Thinking effort
      </span>
      <div
        className="composer-unified__effort-pills"
        role="radiogroup"
        aria-labelledby={`${panelId}-effort-label`}
        onKeyDown={(e) => {
          const v = moveHorizontalFocus(
            e,
            '[role="radio"]:not(:disabled)',
            true,
          )?.dataset.effortValue;
          if (v) pick(v);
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
            disabled={disabled}
            className="composer-unified__effort-pill"
            onClick={() => pick(c.value)}
          >
            {effortChipLabel(c.value, c.name)}
          </button>
        ))}
      </div>
    </div>
  );
}

const row = (
  key: string,
  id: string,
  opt: SearchablePickerOption,
  sel: boolean,
  stop: boolean,
  off: boolean,
  fav: boolean,
  sk: string,
  onSel: (id: string) => void,
) => (
  <div key={key} className="composer-model-picker__row">
    <PickerOption
      id={id}
      candidate={opt}
      active={false}
      selected={sel}
      tabIndex={stop ? 0 : -1}
      showSelectedCheck
      disabled={off}
      onSelect={onSel}
    />
    <button
      type="button"
      tabIndex={-1}
      className="composer-model-picker__star"
      aria-label={`${fav ? "Unstar" : "Star"} ${opt.label}`}
      aria-pressed={fav}
      onClick={(e) => (e.stopPropagation(), toggleModelStarred(sk, opt.id))}
    >
      <StarIcon size={13} aria-hidden="true" />
    </button>
  </div>
);

export function ChatModelPicker({
  listboxId,
  bindingId,
  models,
  selectedId,
  disabled,
  onSelect,
  showTitle = true,
  starred,
}: {
  listboxId: string;
  bindingId?: string | null;
  models: readonly ComposerModelChoice[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (modelId: string) => void;
  showTitle?: boolean;
  starred?: {
    tabs: readonly HarnessDefinition[];
    query: string;
    u: UnifiedHarnessPickerProps;
    onDismiss: () => void;
  };
}) {
  const starKey = bindingId ?? "default";
  const allStarred = useAllStarredModels();
  const starredIds = useMemo(
    () => allStarred[starKey] ?? [],
    [allStarred, starKey],
  );
  const { visible, groups } = useMemo(() => {
    if (starred)
      return {
        visible: [],
        groups: new Map<string, SearchablePickerOption[]>(),
      };
    const slice = models.slice(0, MAX_VISIBLE_MODELS);
    const counts: Record<string, number> = {};
    const names = slice.map((m) => {
      const l = formatModelDisplayName(m.name);
      counts[l] = (counts[l] ?? 0) + 1;
      return l;
    });
    const map = new Map<string, SearchablePickerOption[]>();
    const fav: SearchablePickerOption[] = [];
    slice.forEach((m, i) => {
      const label = names[i]!;
      const dup = counts[label]! > 1;
      const opt: SearchablePickerOption = {
        id: m.id,
        label,
        subtitle: dup ? m.id : undefined,
        accessibleLabel: dup ? `${label} (${m.id})` : undefined,
      };
      if (starredIds.includes(m.id)) fav.push(opt);
      else
        (
          map.get(m.group ?? "") ??
          map.set(m.group ?? "", []).get(m.group ?? "")!
        ).push(opt);
    });
    return {
      visible: slice,
      groups: fav.length ? new Map([["Starred", fav], ...map]) : map,
    };
  }, [starred, models, starredIds]);

  let content;
  if (starred) {
    const { tabs, query, u, onDismiss } = starred;
    const all = tabs.flatMap((h) => {
      const key = h.bindingId ?? h.id;
      const ids = allStarred[key] ?? (h.id !== key ? allStarred[h.id] : []);
      if (!ids?.length) return [];
      const known =
        h.id === u.selectedHarnessId
          ? models
          : (cachedHarnessModels(harnessModelIdentity(h)) ?? []);
      return ids.map((id) => ({
        h,
        key,
        id,
        label: formatModelDisplayName(
          known.find((m) => m.id === id)?.name ?? id,
        ),
      }));
    });
    const list = query
      ? all.filter((e) =>
          `${e.label} ${e.id} ${e.h.name}`.toLocaleLowerCase().includes(query),
        )
      : all;
    if (!list.length)
      return (
        <p className="menu-empty">
          {all.length
            ? "No matching starred models"
            : "Star models from any harness for quick switching"}
        </p>
      );
    content = list.map((e, i) =>
      row(
        `${e.h.id}:${e.id}`,
        `${listboxId}-star-${i}`,
        {
          id: e.id,
          label: e.label,
          subtitle: e.h.name,
          icon: e.h.brand ?? "generic",
        },
        e.h.id === u.selectedHarnessId && e.id === selectedId,
        i === 0,
        disabled,
        true,
        e.key,
        () =>
          e.h.id === u.selectedHarnessId
            ? onSelect(e.id)
            : (u.onSelectHarness(e.h.id, e.id), onDismiss()),
      ),
    );
  } else {
    const tabStop = visible.some((m) => m.id === selectedId)
      ? selectedId
      : visible[0]?.id;
    content = Array.from(groups, ([group, opts]) => {
      const rows = opts.map((c) =>
        row(
          c.id,
          `${listboxId}-${encodeURIComponent(c.id)}`,
          c,
          c.id === selectedId,
          c.id === tabStop,
          disabled,
          starredIds.includes(c.id),
          starKey,
          onSelect,
        ),
      );
      return group ? (
        <div key={group} role="group" aria-label={group}>
          <p className="menu-group-label" aria-hidden="true">
            {group}
          </p>
          {rows}
        </div>
      ) : (
        <Fragment key="">{rows}</Fragment>
      );
    });
  }

  return (
    <>
      {!starred && showTitle && (
        <p id={`${listboxId}-t`} className="composer-model-picker__title">
          Select model
        </p>
      )}
      <div
        className="composer-model-picker__list"
        role="listbox"
        id={listboxId}
        aria-labelledby={!starred && showTitle ? `${listboxId}-t` : undefined}
        aria-label={
          starred ? "Starred models" : showTitle ? undefined : "Select model"
        }
      >
        {content}
      </div>
      {!starred && visible.length < models.length && (
        <p className="menu-empty" role="status">
          Showing first {MAX_VISIBLE_MODELS} models
        </p>
      )}
    </>
  );
}
