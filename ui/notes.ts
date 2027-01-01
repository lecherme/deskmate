// Facts the model needs mid-conversation. The system prompt stays fixed for a whole chat,
// because changing it would make the API bill the entire history again at the uncached
// price (about 17x on M4). So changes go in front of the user's next message instead.
import type { Failure, Undone } from "./undo-talk.js";

export type Folder = { path: string; name: string; writable: boolean };

export const folderList = ([workspace, ...shared]: Folder[]) =>
  [
    `- ${workspace.path} (your workspace, can be changed). Relative paths start here.`,
    ...shared.map((f) => `- ${f.path} (${f.writable ? "can be changed" : "read-only"}). Use full paths.`),
  ].join("\n");

// Why a file could not be put back at `origin`, for the model; explain() tells the user.
const WHY: Record<string, (origin: string) => string> = {
  CHANGED: () => "the user has edited, moved or replaced it since, so it was left alone",
  NOT_SAME: () => "the file there now is not the one you moved there, so it was left alone",
  NOT_OURS: () => "the file there now has the same text but is not the one you wrote; the user may have made it, so it was left alone",
  NO_RECORD: () => "there is no record of whether the file there now is the one you wrote, so it was left alone",
  NOT_FOUND: () => "it is no longer there",
  ALREADY_EXISTS: (origin) => `there is another file at ${origin}. That one was not restored by the undo; it is not the file you changed, and it was left alone`,
  NO_BACKUP: () => "the backup of the old version can't be used; it may still be in the trash",
  READ_ONLY: () => "the folder is read-only now",
  NOT_ALLOWED: () => "the folder is no longer shared",
  WAITS: () => "a later change to the same file has to be undone first",
};

// What an undo really did, file by file: left to work it out from folder listings, a model mixed
// up which file was back. Paths are written as the model writes them, and quoted, so that they
// can't contain the blank line that ends a note.
export function undoNote({ restored, back, failed, unsure }: Undone, workspace: string): string {
  const quote = (p: string) => JSON.stringify(p.startsWith(`${workspace}/`) ? p.slice(workspace.length + 1) : p);
  const list = <T>(items: T[], line: (item: T) => string) => [...items.slice(0, 20).map((i) => `- ${line(i)}`), ...(items.length > 20 ? [`- and ${items.length - 20} more, not listed here`] : [])];
  const why = (f: Failure) => (WHY[f.code] ?? (() => `an error (${f.code})`))(quote(f.origin));
  return `[deskmate] ${[
    restored ? `The user undid ${restored} of the file changes you made.` : "The user tried to undo file changes you made, but no changes were undone.",
    ...list(back, (b) => `${quote(b.path)}: undone. ${b.now ? `It is now at ${quote(b.now)}.` : "You had created it, so it is in the trash now."}`),
    ...list(failed, (f) => `${quote(f.path)}: could not be undone. ${f.now ? `It is still at ${quote(f.now)}. ` : ""}Reason: ${why(f)}.`),
    ...list(unsure, (p) => `${quote(p)}: left alone, because it is uncertain whether it had been changed.`),
    "Look at the folders and files again before relying on them.",
  ].join("\n")}\n\n`;
}

// For chats saved before undoNote.
export const UNDO_NOTE =
  "[deskmate] The user undid the most recent file changes you made; look at the folders and files again before relying on them.\n\n";

export const GO_NOTE = "[deskmate] The user accepted your plan. Plan mode is off, so carry the plan out now.\n\n";

export const foldersNote = (folders: Folder[]) =>
  `[deskmate] The user changed which folders you can see. This list replaces every earlier one:\n${folderList(folders)}\n\n`;

// Notes are for the model only, so the chat shows the message without them.
export const stripNotes = (text: string) => text.replace(/^(?:\[deskmate\] [\s\S]*?\n\n)+/, "");
