// Turns conversation messages into what the chat shows. Used both live and for saved
// chats, so the screen always matches what the model remembers.
import { INTERJECT_NOTE } from "../src/core/loop.js";
import type { Message, TextBlock, ToolResultBlock, ToolUseBlock } from "../src/core/types.js";
import { stripNotes, type Folder } from "./notes.js";

export type State = "waiting" | "ok" | "failed" | "denied" | "stopped" | "planned" | "changed" | "interrupted";
type Step = { kind: "step"; id: string; name: string; label: string; state: State; detail: string };
// `task` is Rust's number for it, `chat` where it happened. `earlier`: from before this chat was opened.
export type Undo = { kind: "undo"; task: number; chat: string; count: number; done: boolean; earlier?: boolean; retry?: boolean };
export type Entry = { kind: "user" | "assistant" | "notice"; text: string } | Step | Undo;

const base = (p: string) => p.split("/").pop() || p;
const dir = (p: string) => p.split("/").slice(0, -1).join("/");
const place = (d: string) => (d && d !== "." ? `「${d}」` : "工作文件夹");

// A shared folder's name, with as many of the folders above it as it takes to tell it from the
// others. It also must not look like a folder inside another one.
function label(f: Folder, shared: Folder[]): string {
  const parts = f.path.split("/");
  const others = shared.filter((o) => o !== f);
  for (let n = 1; n < parts.length; n++) {
    const tail = parts.slice(-n).join("/");
    if (!others.some((o) => o.path.endsWith(`/${tail}`) || (n > 1 && o.name === parts.at(-n)))) return tail;
  }
  return f.path;
}

// Full paths are long; show them from the shared folder's name on.
export function short(p: string, folders: Folder[]): string {
  const f = folders.find((f) => p === f.path || p.startsWith(`${f.path}/`));
  if (!f) return p;
  return f === folders[0] ? p.slice(f.path.length + 1) || "." : label(f, folders.slice(1)) + p.slice(f.path.length);
}

// Models sometimes leave out arguments, so nothing here may assume they are present.
function moveText(from: string, to: string): string {
  if (dir(from) === dir(to)) return `改名为 ${base(to)}`;
  return `移到${place(dir(to))}` + (base(from) === base(to) ? "" : `，并改名为 ${base(to)}`);
}

function describe(name: string, input: any, folders: Folder[]): string {
  const path = short(String(input?.path || "."), folders);
  const from = short(String(input?.from), folders), to = short(String(input?.to), folders);
  switch (name) {
    case "list_dir": return path === "." ? "看看工作文件夹" : `看看文件夹 ${path}`;
    case "read_file": return `读 ${path}`;
    case "write_file": return `写 ${path}`;
    case "move_file": return `${base(from)} ${moveText(from, to)}`;
    case "delete_file": return `删除 ${path}`;
    default: return name;
  }
}

function detailOf(name: string, result: { content: string; is_error?: boolean }): string {
  if (result.is_error) {
    const { code, message } = JSON.parse(result.content).error;
    return name === "read_file" && code === "TOOL_FAILED" ? `程序没读成，文件可能是好的。\n错误信息：${message}` : message;
  }
  return name === "list_dir" || name === "read_file" ? result.content : "";
}

// The part of a long document that was read, going by the last line of the result.
function partOf(content: string): string {
  const last = content.slice(content.lastIndexOf("\n") + 1);
  const pages = last.match(/^\[pages (\d+)-(\d+) of (\d+)/);
  const range = pages && (pages[1] === pages[2] ? pages[1] : `${pages[1]}–${pages[2]}`);
  if (pages) return `（第 ${range} 页，共 ${pages[3]} 页）`;
  const lines = last.match(/^\[lines (\d+)-(\d+) of (\d+)(?:, up to sheet \d+ of \d+: (.+?)(?:, hidden)?; )?/);
  return lines ? `（第 ${lines[1]}–${lines[2]} 行，共 ${lines[3]} 行${lines[4] ? `，读到工作表「${lines[4]}」` : ""}）` : "";
}

// Rust logs one undoable change for each successful call of these.
const CHANGES = new Set(["write_file", "move_file", "delete_file"]);

// Adds one message to the entries and returns how many changes it reports, which the undo button covers.
export function show(entries: Entry[], m: Message, folders: Folder[]): number {
  if (typeof m.content === "string") {
    if (m.role === "user") entries.push({ kind: "user", text: stripNotes(m.content) });
    return 0;
  }
  let changed = 0;
  for (const b of m.content) {
    if (b.type === "text" && m.role === "assistant") {
      const text = (b as TextBlock).text.trim();
      if (text) entries.push({ kind: "assistant", text });
    } else if (b.type === "text" && (b as TextBlock).text.startsWith(INTERJECT_NOTE)) {
      entries.push({ kind: "user", text: (b as TextBlock).text.slice(INTERJECT_NOTE.length) });
    } else if (b.type === "tool_use") {
      const c = b as ToolUseBlock;
      entries.push({ kind: "step", id: c.id, name: c.name, label: describe(c.name, c.input, folders), state: "waiting", detail: "" });
    } else if (b.type === "tool_result") {
      const result = b as ToolResultBlock;
      const step = [...entries].reverse().find((e): e is Step => e.kind === "step" && e.id === result.tool_use_id);
      if (!step) continue;
      const code = result.is_error ? JSON.parse(result.content).error.code : "";
      step.state = !code ? "ok" : code === "DENIED" ? "denied" : code === "STOPPED" ? "stopped" : code === "PLAN_MODE" ? "planned" : code === "CHANGED" ? "changed" : code === "INTERRUPTED" ? "interrupted" : "failed";
      step.detail = step.state === "ok" || step.state === "failed" ? detailOf(step.name, result) : "";
      if (step.name === "read_file" && step.state === "ok") step.label += partOf(result.content);
      if (CHANGES.has(step.name) && step.state === "ok") changed++;
    }
  }
  return changed;
}
