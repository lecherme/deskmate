import { lstat, mkdir, readdir, readFile, realpath, rename, stat, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import { ToolError, type Tool } from "../core/tools.js";

// Resolve a model-supplied path and refuse anything outside the workspace,
// including escapes through symlinks. M2 replaces this with a fuller policy layer.
export async function resolveInWorkspace(workspace: string, p: string): Promise<string> {
  const root = await realpath(workspace);
  const target = path.resolve(root, p);
  // The target may not exist yet (write_file), so check its deepest existing ancestor.
  let existing = target;
  for (;;) {
    try {
      existing = await realpath(existing);
      break;
    } catch {
      // It exists but can't be resolved: a dangling symlink, which a write would follow.
      if (await lstat(existing).catch(() => null)) {
        throw new ToolError("OUTSIDE_WORKSPACE", `${p} goes through a broken link`, "Use a different path.");
      }
      const parent = path.dirname(existing);
      if (parent === existing) break;
      existing = parent;
    }
  }
  const inside = (q: string) => q === root || q.startsWith(root + path.sep);
  if (!inside(target) || !inside(existing)) {
    throw new ToolError("OUTSIDE_WORKSPACE", `${p} is outside the workspace`, "Use a path relative to the workspace root.");
  }
  return target;
}

const MAX_LINES = 400;

export const listDir: Tool = {
  kind: "read",
  spec: {
    name: "list_dir",
    description: "List files and folders in a workspace directory. Folders end with '/'.",
    input_schema: {
      type: "object",
      properties: { path: { type: "string", description: "Relative to the workspace root. Default '.'." } },
    },
  },
  async run(input: { path?: string }, ctx) {
    const dir = await resolveInWorkspace(ctx.workspace, input.path ?? ".");
    const entries = await readdir(dir, { withFileTypes: true }).catch(() => {
      throw new ToolError("NOT_FOUND", `No directory at ${input.path ?? "."}`, "Call list_dir on the parent first.");
    });
    if (entries.length === 0) return "(empty)";
    return entries.map((e) => (e.isDirectory() ? `${e.name}/` : e.name)).sort().join("\n");
  },
};

export const readFileTool: Tool = {
  kind: "read",
  spec: {
    name: "read_file",
    description: `Read a text file. Returns at most ${MAX_LINES} lines; use offset to page through longer files.`,
    input_schema: {
      type: "object",
      properties: {
        path: { type: "string" },
        offset: { type: "integer", description: "1-based line to start from. Default 1." },
      },
      required: ["path"],
    },
  },
  async run(input: { path: string; offset?: number }, ctx) {
    const file = await resolveInWorkspace(ctx.workspace, input.path);
    const st = await stat(file).catch(() => null);
    if (!st) throw new ToolError("NOT_FOUND", `No file at ${input.path}`, "Check the name with list_dir.");
    if (st.isDirectory()) throw new ToolError("IS_DIRECTORY", `${input.path} is a directory`, "Use list_dir.");
    const lines = (await readFile(file, "utf8")).split("\n");
    const start = Math.max(1, input.offset ?? 1);
    const end = Math.min(lines.length, start + MAX_LINES - 1);
    const body = lines.slice(start - 1, end).join("\n");
    return end < lines.length
      ? `${body}\n[lines ${start}-${end} of ${lines.length}; call again with offset=${end + 1} for more]`
      : body;
  },
};

export const writeFileTool: Tool = {
  kind: "write",
  spec: {
    name: "write_file",
    description: "Create or overwrite a text file in the workspace. Parent folders are created as needed.",
    input_schema: {
      type: "object",
      properties: { path: { type: "string" }, content: { type: "string" } },
      required: ["path", "content"],
    },
  },
  async needsApproval(input: { path: string }, ctx) {
    const file = await resolveInWorkspace(ctx.workspace, input.path);
    return (await lstat(file).catch(() => null)) !== null;
  },
  async run(input: { path: string; content: string }, ctx) {
    const file = await resolveInWorkspace(ctx.workspace, input.path);
    await mkdir(path.dirname(file), { recursive: true });
    await writeFile(file, input.content);
    return `Wrote ${input.content.length} chars to ${input.path}`;
  },
};

export const moveFile: Tool = {
  kind: "destructive",
  spec: {
    name: "move_file",
    description: "Move or rename a file or folder inside the workspace. Parent folders of the destination are created as needed. Never overwrites.",
    input_schema: {
      type: "object",
      properties: {
        from: { type: "string" },
        to: { type: "string", description: "Full destination path including the file name, not just a folder." },
      },
      required: ["from", "to"],
    },
  },
  async run(input: { from: string; to: string }, ctx) {
    const src = await resolveInWorkspace(ctx.workspace, input.from);
    const dst = await resolveInWorkspace(ctx.workspace, input.to);
    if (src === (await realpath(ctx.workspace))) throw new ToolError("INVALID", "Cannot move the workspace root");
    if (!(await lstat(src).catch(() => null))) throw new ToolError("NOT_FOUND", `No file at ${input.from}`, "Check the name with list_dir.");
    if (await lstat(dst).catch(() => null)) {
      throw new ToolError("ALREADY_EXISTS", `${input.to} already exists`, "Pick another name, or include the file name if 'to' is a folder.");
    }
    await mkdir(path.dirname(dst), { recursive: true });
    await rename(src, dst);
    return `Moved ${input.from} -> ${input.to}`;
  },
};

export const deleteFile: Tool = {
  kind: "destructive",
  spec: {
    name: "delete_file",
    description: "Permanently delete one file from the workspace. Folders are not deleted.",
    input_schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
  },
  async run(input: { path: string }, ctx) {
    const file = await resolveInWorkspace(ctx.workspace, input.path);
    const st = await lstat(file).catch(() => null);
    if (!st) throw new ToolError("NOT_FOUND", `No file at ${input.path}`, "Check the name with list_dir.");
    if (st.isDirectory()) throw new ToolError("IS_DIRECTORY", `${input.path} is a folder`, "Only files can be deleted.");
    await unlink(file);
    return `Deleted ${input.path}`;
  },
};

export const fsTools: Tool[] = [listDir, readFileTool, writeFileTool, moveFile, deleteFile];
