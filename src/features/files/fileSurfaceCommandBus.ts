import {
  LARGE_FILE_BYTES,
  LARGE_FILE_LINES,
  type EditorContent,
} from "./editor/editorContent";
export type FileSurfaceCommand =
  "find" | "replace" | "goToLine" | "goToSymbol" | "save";

export interface FileSurfaceCommands {
  available: (command: FileSurfaceCommand) => boolean;
  run: (command: FileSurfaceCommand) => void;
}

const surfaces: FileSurfaceCommands[] = [];

export function registerFileSurfaceCommands(
  commands: FileSurfaceCommands,
): () => void {
  surfaces.push(commands);
  return () => {
    const at = surfaces.lastIndexOf(commands);
    if (at >= 0) surfaces.splice(at, 1);
  };
}

export function fileSurfaceCommandAvailable(
  command: FileSurfaceCommand,
): boolean {
  return surfaces.at(-1)?.available(command) ?? false;
}

export function runFileSurfaceCommand(command: FileSurfaceCommand): boolean {
  const surface = surfaces.at(-1);
  if (!surface?.available(command)) return false;
  surface.run(command);
  return true;
}

if (typeof window !== "undefined") {
  const onOpenGoToLine = () => {
    runFileSurfaceCommand("goToLine");
  };
  window.addEventListener("sage:open-go-to-line", onOpenGoToLine);
  if (import.meta.hot) {
    import.meta.hot.dispose(() => {
      window.removeEventListener("sage:open-go-to-line", onOpenGoToLine);
    });
  }
}

export function isLargeFileContent(content: EditorContent): boolean {
  if (content.length > LARGE_FILE_BYTES) return true;
  if (typeof content !== "string") return content.lines > LARGE_FILE_LINES;
  if (content.length < LARGE_FILE_LINES) return false;
  let lines = 1;
  for (let index = content.indexOf("\n"); index !== -1;) {
    lines += 1;
    if (lines > LARGE_FILE_LINES) return true;
    index = content.indexOf("\n", index + 1);
  }
  return false;
}
