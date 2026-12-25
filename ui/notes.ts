// Facts the model needs mid-conversation. The system prompt stays fixed for a whole chat,
// because changing it would make the API bill the entire history again at the uncached
// price (about 17x on M4). So changes go in front of the user's next message instead.
export type Folder = { path: string; name: string; writable: boolean };

export const folderList = ([workspace, ...shared]: Folder[]) =>
  [
    `- ${workspace.path} (your workspace, can be changed). Relative paths start here.`,
    ...shared.map((f) => `- ${f.path} (${f.writable ? "can be changed" : "read-only"}). Use full paths.`),
  ].join("\n");

export const UNDO_NOTE =
  "[deskmate] The user undid the most recent file changes you made; look at the folders and files again before relying on them.\n\n";

export const GO_NOTE = "[deskmate] The user accepted your plan. Plan mode is off, so carry the plan out now.\n\n";

export const foldersNote = (folders: Folder[]) =>
  `[deskmate] The user changed which folders you can see. This list replaces every earlier one:\n${folderList(folders)}\n\n`;

// Notes are for the model only, so the chat shows the message without them.
export const stripNotes = (text: string) => text.replace(/^(?:\[deskmate\] [\s\S]*?\n\n)+/, "");
