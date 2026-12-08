import { invokeNative } from "../../../ports/nativeInvoke";

export interface TitlePreferences {
  enabled: boolean;
  modelOverrides: Record<string, string>;
}

export const DEFAULT_TITLE_PREFERENCES: TitlePreferences = {
  enabled: true,
  modelOverrides: {},
};

export function decodeTitlePreferences(raw: unknown): TitlePreferences {
  if (!raw || typeof raw !== "object") {
    return DEFAULT_TITLE_PREFERENCES;
  }
  const candidate = raw as {
    enabled?: unknown;
    modelOverrides?: unknown;
  };
  const modelOverrides: Record<string, string> = {};
  if (
    candidate.modelOverrides &&
    typeof candidate.modelOverrides === "object"
  ) {
    for (const [key, value] of Object.entries(
      candidate.modelOverrides as Record<string, unknown>,
    )) {
      if (typeof value === "string" && value.trim()) {
        modelOverrides[key] = value.trim();
      }
    }
  }
  return {
    enabled: typeof candidate.enabled === "boolean" ? candidate.enabled : true,
    modelOverrides,
  };
}

export const getTitlePreferences = () =>
  invokeNative<unknown>("get_title_preferences");

export const setTitlePreferences = (preferences: unknown) =>
  invokeNative<unknown>("set_title_preferences", { preferences });

export function buildTitleModelOptions(
  harnessId: string | undefined,
  models: readonly { id: string; name: string }[],
): Array<{ id: string; label: string }> {
  const options: Array<{ id: string; label: string }> = [];
  if (
    harnessId === "claude-code" &&
    !models.some((model) => model.id === "haiku")
  ) {
    options.push({ id: "haiku", label: "Claude Haiku (fast)" });
  }
  for (const model of models.slice(0, 200)) {
    options.push({ id: model.id, label: model.name });
  }
  return options;
}
