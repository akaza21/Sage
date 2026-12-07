import { invokeNative } from "./nativeInvoke";
import type { PromptAttachmentsPort } from "./promptAttachments";

/** Saved browser passwords; see `browser/passwords/commands.rs`. Replies are
 * admitted in `savedPasswords.ts`. Only Reveal returns a password. */
export function passwordsOverview(query: string): Promise<unknown> {
  return invokeNative("browser_passwords", { query });
}

export function passwordsImportCsv(): Promise<unknown> {
  return invokeNative("browser_passwords_import_csv");
}

/** True acknowledges rollback; false means cancellation was too late. */
export function passwordsCancelImport(): Promise<unknown> {
  return invokeNative("browser_passwords_cancel_import");
}

export function passwordsDeleteImportedFile(): Promise<unknown> {
  return invokeNative("browser_passwords_delete_imported_file");
}

export function passwordsUpdate(
  id: string,
  username: string,
  password: string | null,
): Promise<unknown> {
  return invokeNative("browser_passwords_update", { id, username, password });
}

export function passwordsDelete(id: string): Promise<unknown> {
  return invokeNative("browser_passwords_delete", { id });
}

export function passwordsDeleteAll(): Promise<unknown> {
  return invokeNative("browser_passwords_delete_all");
}

export function passwordsReveal(id: string): Promise<unknown> {
  return invokeNative("browser_passwords_reveal", { id });
}

export function passwordsCopy(id: string): Promise<unknown> {
  return invokeNative("browser_passwords_copy", { id });
}

/**
 * The page's CSP nonce for `<style>` elements, or "" when it has none.
 *
 * Tauri marks every `<style>` in index.html at build time and, on each load,
 * swaps in a fresh nonce that it also adds to style-src. A nonce in style-src
 * makes the browser ignore 'unsafe-inline', so a `<style>` a library injects
 * at runtime is refused unless it carries the same nonce. Browsers blank the
 * attribute once the policy applies, so the value is read from the property.
 */
export function styleNonce(document: Document = globalThis.document): string {
  return (
    document.head?.querySelector<HTMLStyleElement>("style[nonce]")?.nonce ?? ""
  );
}

/**
 * Runs `create` so that each `<style>` element `document` creates meanwhile
 * carries the style nonce. For libraries with no nonce option that create
 * their style elements synchronously. Parsed markup is unaffected, so the
 * nonce still refuses an injected `<style>`.
 */
export function withStyleNonce<T>(document: Document, create: () => T): T {
  const nonce = styleNonce(document);
  if (!nonce || Object.hasOwn(document, "createElement")) return create();
  const createElement = document.createElement;
  Object.defineProperty(document, "createElement", {
    configurable: true,
    value(this: Document, ...args: Parameters<Document["createElement"]>) {
      const element = createElement.apply(this, args);
      if (element instanceof HTMLStyleElement) element.nonce = nonce;
      return element;
    },
  });
  try {
    return create();
  } finally {
    delete (document as { createElement?: unknown }).createElement;
  }
}

export const nativePromptAttachments: PromptAttachmentsPort = {
  stagePromptFiles: (request) =>
    invokeNative("stage_prompt_files", { request }),
  stagePromptText: (request) => invokeNative("stage_prompt_text", { request }),
  listPromptFiles: (owner) => invokeNative("list_prompt_files", { owner }),
  removePromptFile: (request) =>
    invokeNative("remove_prompt_file", { request }),
  handOffPromptFiles: (request) =>
    invokeNative("hand_off_prompt_files", { request }),
  releaseDraftPromptFiles: (draft) =>
    invokeNative("release_draft_prompt_files", { draft }),
};
