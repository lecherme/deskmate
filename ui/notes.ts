// Facts the model needs mid-conversation. The system prompt stays fixed for a whole chat,
// because changing it would make the API bill the entire history again at the uncached
// price (about 17x on M4). So changes go in front of the user's next message instead.
import type { Undone } from "./undo-talk.js";

export type Folder = { path: string; name: string; writable: boolean };

export const folderList = ([workspace, ...shared]: Folder[]) =>
  [
    `- ${workspace.path} (your workspace, can be changed). Relative paths start here.`,
    ...shared.map((f) => `- ${f.path} (${f.writable ? "can be changed" : "read-only"}). Use full paths.`),
  ].join("\n");

// What an undo really did. Quoted paths can't contain the blank line that ends a note.
export function undoNote({ restored, failed, unsure }: Undone): string {
  const list = (paths: string[]) => paths.slice(0, 20).map((p) => JSON.stringify(p)).join(", ") + (paths.length > 20 ? ` and ${paths.length - 20} more` : "");
  const parts = [
    restored ? `The user undid ${restored} of the file changes you made.` : "The user tried to undo file changes you made, but no changes were undone.",
    failed.length && `These could not be undone: ${list(failed.map((f) => f.path))}.`,
    unsure.length && `These were left alone, because it is uncertain whether they had been changed: ${list(unsure)}.`,
    "Look at the folders and files again before relying on them.",
  ];
  return `[deskmate] ${parts.filter(Boolean).join(" ")}\n\n`;
}

// For chats saved before undoNote.
export const UNDO_NOTE =
  "[deskmate] The user undid the most recent file changes you made; look at the folders and files again before relying on them.\n\n";

export const GO_NOTE = "[deskmate] The user accepted your plan. Plan mode is off, so carry the plan out now.\n\n";

export const foldersNote = (folders: Folder[]) =>
  `[deskmate] The user changed which folders you can see. This list replaces every earlier one:\n${folderList(folders)}\n\n`;

// Notes are for the model only, so the chat shows the message without them.
export const stripNotes = (text: string) => text.replace(/^(?:\[deskmate\] [\s\S]*?\n\n)+/, "");
