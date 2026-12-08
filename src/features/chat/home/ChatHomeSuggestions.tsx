import { useHarnessModels } from "../../../app/workbenchReads";
import {
  formatKeymapChords,
  keymapBinding,
} from "../../../domain/keymapRegistry";
import { formatModelDisplayName } from "../../../domain/modelDisplayName";
import { usesMetaModifier } from "../../../ui/shortcutLabel";

const STARTERS = [
  "Explain this codebase",
  "Review uncommitted changes",
  "Help debug an issue",
] as const;

export function ChatHomeSuggestions({
  harnessName,
  modelId,
  onSelectStarter,
}: {
  harnessName?: string | null;
  modelId?: string | null;
  onSelectStarter?: (prompt: string) => void;
}) {
  const models = useHarnessModels();
  const apple = usesMetaModifier();
  const modelLabel = modelId
    ? (models.find((m) => m.id === modelId)?.name ??
      formatModelDisplayName(modelId))
    : null;
  const contextText = [harnessName, modelLabel].filter(Boolean).join(" · ");
  const modeChord = formatKeymapChords(
    keymapBinding("toggleWindowMode"),
    apple,
  )[0];
  const paletteChord = formatKeymapChords(
    keymapBinding("commandPalette"),
    apple,
  )[0];

  return (
    <>
      {contextText ? (
        <span className="chat-home__context">{contextText}</span>
      ) : null}
      {onSelectStarter ? (
        <div
          className="chat-home__starters"
          role="group"
          aria-label="Starter prompts"
        >
          {STARTERS.map((prompt) => (
            <button
              key={prompt}
              type="button"
              className="chat-home__starter"
              onClick={() => onSelectStarter(prompt)}
            >
              {prompt}
            </button>
          ))}
        </div>
      ) : null}
      <p className="chat-home__hint">
        Switch to Editor <kbd>{modeChord}</kbd> · Command Palette{" "}
        <kbd>{paletteChord}</kbd>
      </p>
    </>
  );
}
