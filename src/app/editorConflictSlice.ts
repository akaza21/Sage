import type {
  EditorConflictSlice,
  SaveAllFailure,
  SaveAllReport,
} from "./storeSliceTypes";
export type { SaveAllFailure, SaveAllReport };
import { type StateCreator } from "zustand";

import type { WorkbenchState } from "./storeTypes";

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
