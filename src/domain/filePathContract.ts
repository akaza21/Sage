import { parentResource, sameResource } from "./resourceIdentity";
import { utf8ByteLength } from "./text";
import type { ResourceRef } from "./workbench";

const MAX_NEW_FILE_NAME_BYTES = 255;
const MAX_NEW_FILE_PATH_BYTES = 16 * 1024;
const WINDOWS_RESERVED = /^(con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(?:\.|$)/i;

export function validateNewFileBasenameContract(
  basename: string,
): string | null {
  if (!basename || basename.length > MAX_NEW_FILE_NAME_BYTES) {
    return `File name must be 1-${MAX_NEW_FILE_NAME_BYTES} UTF-8 bytes.`;
  }
  const bytes = utf8ByteLength(basename);
  if (bytes === 0 || bytes > MAX_NEW_FILE_NAME_BYTES) {
    return `File name must be 1-${MAX_NEW_FILE_NAME_BYTES} UTF-8 bytes.`;
  }
  if (
    basename === "." ||
    basename === ".." ||
    /[<>:"/\\|?*]/.test(basename) ||
    [...basename].some((character) => {
      const codePoint = character.codePointAt(0)!;
      return codePoint < 32 || codePoint === 127;
    })
  ) {
    return "File name contains a non-portable character.";
  }
  if (basename.endsWith(".") || basename.endsWith(" ")) {
    return "File name cannot end with a dot or space.";
  }
  if (WINDOWS_RESERVED.test(basename)) {
    return "File name is reserved on Windows.";
  }
  return null;
}

export function newFileResource(
  parent: ResourceRef,
  basename: string,
): ResourceRef {
  return {
    rootId: parent.rootId,
    relativePath: parent.relativePath
      ? `${parent.relativePath}/${basename}`
      : basename,
  };
}

export function validateNewFilePath(
  parent: ResourceRef,
  basename: string,
): string | null {
  const nameError = validateNewFileBasenameContract(basename);
  if (nameError) return nameError;
  if (parent.relativePath.length > MAX_NEW_FILE_PATH_BYTES) {
    return `File path exceeds ${MAX_NEW_FILE_PATH_BYTES} UTF-8 bytes.`;
  }
  if (
    parent.relativePath.includes("\\") ||
    parent.relativePath.startsWith("/") ||
    parent.relativePath.endsWith("/") ||
    parent.relativePath
      .split("/")
      .some(
        (segment) =>
          parent.relativePath !== "" &&
          (segment === "" || segment === "." || segment === ".."),
      )
  ) {
    return "Selected parent path is not canonical.";
  }
  const resource = newFileResource(parent, basename);
  return utf8ByteLength(resource.relativePath) > MAX_NEW_FILE_PATH_BYTES
    ? `File path exceeds ${MAX_NEW_FILE_PATH_BYTES} UTF-8 bytes.`
    : null;
}

export function renameTargetResource(
  source: ResourceRef,
  basename: string,
): ResourceRef {
  const parent = parentResource(source);
  const validation = validateNewFilePath(parent, basename);
  if (validation) throw new Error(validation.replace(/^File/, "Rename target"));
  const target = newFileResource(parent, basename);
  if (sameResource(source, target)) {
    throw new Error("Rename target must differ from the source.");
  }
  return target;
}

export function renameFolderTargetResource(
  source: ResourceRef,
  basename: string,
): ResourceRef {
  return renameTargetResource(source, basename);
}
