import {
  lazy,
  Suspense,
  useLayoutEffect,
  useMemo,
  type ComponentProps,
} from "react";
import type { AcpConfigOption } from "../../../domain/acp/acpSessionConfig";
import { selectedConfigChoice } from "../../../domain/acp/acpSessionConfigControls";
import { capitalizeLabel } from "../../../domain/text";
import type ComposerEffortMenu from "./ComposerEffortMenu";

export interface ComposerModelChoice {
  id: string;
  name: string;
  group?: string;
  isDefault?: boolean;
}

export interface DraftEffort {
  chatId?: string;
  value?: string | null;
  onChange?: (value: string) => void;
  bindingId: string;
  modelId: string;
  levels: readonly string[];
}

export function useComposerModelChoices(
  source:
    | readonly ComposerModelChoice[]
    | Extract<AcpConfigOption, { type: "select" }>,
) {
  return useMemo(() => {
    const raw =
      "type" in source
        ? source.options.flatMap((entry) =>
            "group" in entry
              ? entry.options.map((choice) => ({
                  id: choice.value,
                  name: choice.name || choice.value,
                  group: entry.name,
                }))
              : [{ id: entry.value, name: entry.name || entry.value }],
          )
        : source;
    const concrete = raw.filter(
      (m) =>
        !/^default(\s+\(recommended\))?$/i.test(m.name.trim()) &&
        !(m.id.toLowerCase() === "default" && !m.name.trim()),
    );
    return concrete.length ? concrete : raw;
  }, [source]);
}

const EffortMenu = lazy(() => import("./ComposerEffortMenu"));

/**
 * A thinking-level option shows as the level beside the model name, and as a
 * section of the model popover where it is changed. The label reports the
 * level it shows so the model chip can describe it.
 */
export function ComposerEffortControl({
  mode,
  onLabel,
  ...props
}: ComponentProps<typeof ComposerEffortMenu> & {
  mode: "label" | "panel";
  onLabel?: (label: string | null) => void;
}) {
  const choice = selectedConfigChoice(props.option);
  const label = choice ? capitalizeLabel(choice.name) : null;
  useLayoutEffect(() => {
    if (mode === "label") onLabel?.(label);
  }, [label, mode, onLabel]);
  if (!label) return null;
  return mode === "label" ? (
    <span className="composer__model-effort">{label}</span>
  ) : (
    <Suspense fallback={null}>
      <EffortMenu {...props} />
    </Suspense>
  );
}
