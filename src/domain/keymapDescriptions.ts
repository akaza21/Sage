/**
 * Kept apart from `keymapRegistry` so this copy stays out of the startup
 * bundle.
 */
export const KEYMAP_DESCRIPTIONS: Readonly<Record<string, string>> = {
  toggleWindowMode: "Switch between Agent mode and Editor mode.",
  "agent.changes": "Open changes for the focused chat.",
  "agent.files": "Open files for the focused chat.",
  "agent.splitChat": "Split a second chat side by side in Agent mode.",
  "agent.closeSplitChat": "Close the focused split chat pane.",
  "agent.focusLeftPane": "Focus the left chat pane when split.",
  "agent.focusRightPane": "Focus the right chat pane when split.",
  "agent.terminal":
    "Shows or hides the terminal dock without ending its sessions.",
  toggleBottomPanel: "Shows or hides the Editor bottom panel.",
  newTask: "Starts a new chat and switches to Agent mode.",
  toggleSidebar: "Shows or hides the current mode's sidebar.",
  openSettings: "Opens settings for the current mode.",
  chatSearch: "Opens the centered chat search palette.",
  "chat.findInChat": "Search the visible chat's messages.",
  focusComposer: "Moves the caret into the message composer.",
  "voice.toggleDictation": "Toggle voice dictation in the focused input.",
  sendMessage: "Sends the composer contents to the agent.",
  newline: "Adds a new line in the composer instead of sending.",
  save: "Writes the active editor buffer to disk.",
  saveAll: "Saves every open file with unsaved changes.",
  closeEditor:
    "Closes the active editor tab, asking first if it has unsaved changes.",
  find: "Opens the find bar for the active file.",
  replace: "Opens the find bar with its replace row.",
  searchFiles: "Opens workspace Search and focuses the query field.",
  replaceInFiles: "Opens workspace Search with Replace expanded.",
  findNext: "Moves to the next match of the find bar's text.",
  findPrevious: "Moves to the previous match of the find bar's text.",
  goToLine: "Jumps to a line number in the active file.",
  quickOpen: "Opens a file in the project by typing part of its name.",
  commandPalette: "Lists the editor's commands to run one by name.",
  navigateBack:
    "Returns to the previous chat in Agent, or the previous place in the editor.",
  navigateForward: "Undoes a Go back.",
  goToSymbol: "Jumps to a symbol defined in the active file.",
  dismiss: "Closes the preview, go to line, or find bar.",
  commit: "Submits the commit message in Source Control.",
};
