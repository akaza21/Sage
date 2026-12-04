import { formatModelDisplayName } from "../../domain/modelDisplayName";

export function composerModelName(name: string): string {
  return formatModelDisplayName(name);
}
