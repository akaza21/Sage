import { useWorkbenchStore } from "../../app/store";
import { PickerLogo } from "../../ui/PickerLogo";
import { lucideIcon } from "../../ui/leanIconCore";
import { Check } from "../../ui/leanIcons";
import { toggleModelStarred } from "./starredModelsStore";
import type { StarredModelEntry } from "./ComposerModelMenuUnifiedParts";

const Star = lucideIcon("star", [
  "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01z",
]);

/** Cross-harness starred model quick picker inside the unified composer menu. */
export function ComposerStarredModelsList({
  panelId,
  entries,
  hasAnyStarred,
  selectedHarnessId,
  selectedModelId,
  disabled,
  onSelectModel,
  onDismiss,
}: {
  panelId: string;
  entries: readonly StarredModelEntry[];
  hasAnyStarred: boolean;
  selectedHarnessId: string | null;
  selectedModelId: string | null;
  disabled: boolean;
  onSelectModel: (modelId: string) => void;
  onDismiss: () => void;
}) {
  if (entries.length === 0) {
    return (
      <p className="menu-empty">
        {hasAnyStarred
          ? "No matching starred models"
          : "Star models from any harness for quick switching"}
      </p>
    );
  }
  return (
    <div
      className="composer-model-picker__list"
      role="listbox"
      id={panelId}
      aria-label="Starred models"
    >
      {entries.map((entry) => {
        const isSelected =
          entry.harness.id === selectedHarnessId &&
          entry.modelId === selectedModelId;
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
              disabled={disabled}
              onClick={() => {
                if (entry.harness.id === selectedHarnessId) {
                  onSelectModel(entry.modelId);
                } else {
                  void useWorkbenchStore
                    .getState()
                    .selectHarness(entry.harness.id, false, entry.modelId);
                  onDismiss();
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
            <button
              type="button"
              tabIndex={-1}
              className="composer-model-picker__star"
              aria-label={`Unstar ${entry.label}`}
              aria-pressed
              onClick={(e) => {
                e.stopPropagation();
                toggleModelStarred(entry.bindingKey, entry.modelId);
              }}
            >
              <Star size={13} aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
}
