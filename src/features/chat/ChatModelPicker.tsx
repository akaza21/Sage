import { Fragment, useId, useMemo } from "react";
import { PickerOption } from "../../ui/PickerOption";
import type { SearchablePickerOption } from "../../ui/SearchablePicker";
import { composerModelName } from "./composerModelName";

export interface ComposerModelChoice {
  id: string;
  name: string;
  group?: string;
  isDefault?: boolean;
}
export const MAX_VISIBLE_MODELS = 200;

export function ChatModelPicker({
  listboxId,
  models,
  selectedId,
  disabled,
  onSelect,
  showTitle = true,
}: {
  listboxId: string;
  models: readonly ComposerModelChoice[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (modelId: string) => void;
  showTitle?: boolean;
}) {
  const id = useId();
  // Build option data once per catalog: a fresh candidate object on every
  // render would re-render each memoised option on any focus change.
  const groups = useMemo(() => {
    const visible = models.slice(0, MAX_VISIBLE_MODELS);
    const defaults = visible.map((model) =>
      /^default \(recommended\)$/i.test(model.name),
    );
    const names = visible.map((model, index) =>
      defaults[index] ? "Default" : composerModelName(model.name),
    );
    const recommended = visible.some(
      (model, index) => model.isDefault || defaults[index],
    );
    const grouped = new Map<string, SearchablePickerOption[]>();
    visible.forEach((model, index) => {
      const isDefault = model.isDefault || defaults[index];
      const group =
        model.group ??
        (recommended ? (isDefault ? "Recommended" : "Other models") : "");
      const label = names[index]!;
      const duplicate = names.indexOf(label) < names.lastIndexOf(label);
      const options = grouped.get(group) ?? [];
      options.push({
        id: model.id,
        label,
        subtitle: duplicate
          ? model.id
          : isDefault
            ? "Recommended by the harness"
            : undefined,
        accessibleLabel: duplicate ? `${label} (${model.id})` : label,
      });
      grouped.set(group, options);
    });
    return grouped;
  }, [models]);
  // The list is one tab stop, on the selected model, so Tab from it moves on
  // to the thinking level below.
  const visible = models.slice(0, MAX_VISIBLE_MODELS);
  const tabStop = visible.some((model) => model.id === selectedId)
    ? selectedId
    : visible[0]?.id;
  return (
    <>
      {showTitle ? (
        <p id={`${id}-title`} className="composer-model-picker__title">
          Select model
        </p>
      ) : null}
      <div
        id={listboxId}
        className="composer-model-picker__list"
        role="listbox"
        aria-labelledby={showTitle ? `${id}-title` : undefined}
        aria-label={showTitle ? undefined : "Select model"}
      >
        {Array.from(groups, ([group, choices]) => {
          const options = choices.map((candidate) => (
            <PickerOption
              key={candidate.id}
              id={`${id}-${encodeURIComponent(candidate.id)}`}
              candidate={candidate}
              active={false}
              selected={candidate.id === selectedId}
              tabIndex={candidate.id === tabStop ? 0 : -1}
              showSelectedCheck
              disabled={disabled}
              onSelect={onSelect}
            />
          ));
          return group ? (
            <div key={group} role="group" aria-label={group}>
              {group !== "Recommended" && group !== "Other models" ? (
                <p className="menu-group-label" aria-hidden="true">
                  {group}
                </p>
              ) : null}
              {options}
            </div>
          ) : (
            <Fragment key={group}>{options}</Fragment>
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
