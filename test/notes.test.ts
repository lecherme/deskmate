import { expect, it } from "vitest";
import { PLAN_NOTE } from "../src/core/loop.js";
import { foldersNote, GO_NOTE, stripNotes, UNDO_NOTE, undoNote } from "../ui/notes.js";

it("hides notes from the chat but keeps the user's own text", () => {
  const folders = [
    { path: "/home/me/ws", name: "ws", writable: true },
    { path: "/home/me/Desktop", name: "Desktop", writable: false },
  ];
  expect(foldersNote(folders)).toContain("/home/me/Desktop (read-only)");
  expect(stripNotes(UNDO_NOTE + foldersNote(folders) + "第一段\n\n第二段")).toBe("第一段\n\n第二段");
  // Even with a file name made to look like the end of the note.
  const failed = [{ path: "a\n\nb.txt", origin: "/w/a", code: "CHANGED", now: null }];
  expect(stripNotes(undoNote({ restored: 1, failed, unsure: [], back: [] }, "/w") + "整理")).toBe("整理");
  expect(stripNotes(PLAN_NOTE + UNDO_NOTE + GO_NOTE + "整理")).toBe("整理");
  expect(stripNotes("普通消息\n\n[deskmate] 不是开头")).toBe("普通消息\n\n[deskmate] 不是开头");
});
