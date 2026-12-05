import { Fragment, useMemo } from "react";
import { lucideIcon } from "../../ui/leanIconCore";
import { PickerOption } from "../../ui/PickerOption";
import type { SearchablePickerOption } from "../../ui/SearchablePicker";
import { formatModelDisplayName } from "../../domain/modelDisplayName";
import { toggleModelStarred, useStarredModelIds } from "./starredModelsStore";

const Star = lucideIcon("star", [
  "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01z",
]);

export interface ComposerModelChoice {
  id: string;
  name: string;
  group?: string;
  isDefault?: boolean;
}
export const MAX_VISIBLE_MODELS = 200;

export function ChatModelPicker({
  listboxId,
  bindingId,
  models,
  selectedId,
  disabled,
  onSelect,
  showTitle = true,
}: {
  listboxId: string;
  bindingId?: string | null;
  models: readonly ComposerModelChoice[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (modelId: string) => void;
  showTitle?: boolean;
}) {
  const starKey = bindingId ?? "default";
  const starredIds = useStarredModelIds(starKey);
  const visible = models.slice(0, MAX_VISIBLE_MODELS);

  const groups = useMemo(() => {
    const counts: Record<string, number> = {};
    const items = models.slice(0, MAX_VISIBLE_MODELS).map((m) => {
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
      if (starredIds.includes(m.id)) {
        starred.push(opt);
        continue;
      }
      const key = m.group ?? "";
      (map.get(key) ?? map.set(key, []).get(key)!).push(opt);
    }
    return starred.length ? new Map([["Starred", starred], ...map]) : map;
  }, [models, starredIds]);

  // The list is one tab stop, on the selected model, so Tab from it moves on
  // to the thinking level below.
  const tabStop = visible.some((m) => m.id === selectedId)
    ? selectedId
    : visible[0]?.id;
  return (
    <>
      {showTitle ? (
        <p id={`${listboxId}-t`} className="composer-model-picker__title">
          Select model
        </p>
      ) : null}
      <div
        className="composer-model-picker__list"
        role="listbox"
        id={listboxId}
        aria-labelledby={showTitle ? `${listboxId}-t` : undefined}
        aria-label={showTitle ? undefined : "Select model"}
      >
        {Array.from(groups, ([group, choices]) => {
          const options = choices.map((c) => {
            const starred = starredIds.includes(c.id);
            return (
              <div key={c.id} className="composer-model-picker__row">
                <PickerOption
                  id={`${listboxId}-${encodeURIComponent(c.id)}`}
                  candidate={c}
                  active={false}
                  selected={c.id === selectedId}
                  tabIndex={c.id === tabStop ? 0 : -1}
                  showSelectedCheck
                  disabled={disabled}
                  onSelect={onSelect}
                />
                <button
                  type="button"
                  tabIndex={-1}
                  className="composer-model-picker__star"
                  aria-label={`${starred ? "Unstar" : "Star"} ${c.label}`}
                  aria-pressed={starred}
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleModelStarred(starKey, c.id);
                  }}
                >
                  <Star size={13} aria-hidden="true" />
                </button>
              </div>
            );
          });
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
      {models.length > MAX_VISIBLE_MODELS ? (
        <p className="menu-empty" role="status">
          Showing first {MAX_VISIBLE_MODELS} models
        </p>
      ) : null}
    </>
  );
}
