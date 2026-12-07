import type { EditorConflictSlice, SaveAllFailure } from "./types";
export type { SaveAllFailure };
import { type StateCreator } from "zustand";

import type { WorkbenchState } from "../../../app/storeTypes";

/**
 * The actions live in `editorConflictActions`, which loads on first use,
 * outside the initial bundle.
 */
export const createEditorConflictSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  EditorConflictSlice
> = () => ({
  saveAllReport: null,
  editorCompareKey: null,
});
