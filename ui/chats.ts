// Saved chats. Rust stores each as a JSONL file; see src-tauri/src/chats.rs.
import { invoke } from "@tauri-apps/api/core";
import type { Message } from "../src/core/types.js";
import type { Folder } from "./notes.js";

export type Meta = { type: "meta"; title: string; folder: { path: string; name: string }; folders?: Folder[] };
export type ChatRecord = Meta | ({ type: "message" } & Message) | { type: "undo"; text: string; note?: string } | { type: "folders"; folders: Folder[] };
export type ChatInfo = { id: string; meta: Meta; updated: number };

export const listChats = () => invoke<ChatInfo[]>("list_chats");
export const readChat = (id: string) => invoke<ChatRecord[]>("read_chat", { id });
export const deleteChat = (id: string) => invoke<void>("delete_chat", { id });

// Writes one after another, so records keep their order.
let writing: Promise<unknown> = Promise.resolve();
export function saveRecord(id: string, record: ChatRecord): Promise<void> {
  const write = writing.then(() => invoke<void>("append_chat", { id, record }));
  writing = write.catch(() => {});
  return write;
}
