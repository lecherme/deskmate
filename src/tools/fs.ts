import { lstat, mkdir, readdir, readFile, realpath, rename, stat, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import { ToolError, type Tool } from "../core/tools.js";
import { fsSpecs, MAX_CHARS, MAX_ENTRIES, MAX_FILE_BYTES, MAX_LINES } from "./fs-specs.js";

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
  if ([target, existing].some((q) => path.relative(root, q).split(path.sep).some((part) => part.startsWith(".")))) {
    throw new ToolError("HIDDEN", `Names starting with "." are never opened, whether or not they exist: ${p}`, "They often hold passwords. Tell the user you don't open them, and don't suggest a way around it.");
  }
  return target;
}

export const listDir: Tool = {
  kind: "read",
  spec: fsSpecs.list_dir,
  async run(input: { path?: string }, ctx) {
    const dir = await resolveInWorkspace(ctx.workspace, input.path ?? ".");
    const entries = await readdir(dir, { withFileTypes: true }).catch(() => {
      throw new ToolError("NOT_FOUND", `No directory at ${input.path ?? "."}`, "Call list_dir on the parent first.");
    });
    const names = entries.filter((e) => !e.name.startsWith(".")).map((e) => (e.isDirectory() ? `${e.name}/` : e.name)).sort();
    if (names.length === 0) return "(empty)";
    if (names.length <= MAX_ENTRIES) return names.join("\n");
    return [...names.slice(0, MAX_ENTRIES), `[first ${MAX_ENTRIES} of ${names.length} entries]`].join("\n");
  },
};

export const readFileTool: Tool = {
  kind: "read",
  spec: fsSpecs.read_file,
  async run(input: { path: string; offset?: number }, ctx) {
    const file = await resolveInWorkspace(ctx.workspace, input.path);
    const st = await stat(file).catch(() => null);
    if (!st) throw new ToolError("NOT_FOUND", `No file at ${input.path}`, "Check the name with list_dir.");
    if (st.isDirectory()) throw new ToolError("IS_DIRECTORY", `${input.path} is a directory`, "Use list_dir.");
    if (st.size > MAX_FILE_BYTES) throw new ToolError("TOO_LARGE", `${input.path} is larger than 20 MB`, "Tell the user it is too large to read.");
    const lines = (await readFile(file, "utf8")).split("\n");
    const start = Math.max(1, input.offset ?? 1);
    const body: string[] = [];
    let size = 0;
    for (const line of lines.slice(start - 1, start - 1 + MAX_LINES)) {
      size += line.length + 1;
      if (size > MAX_CHARS && body.length) break;
      body.push(line);
    }
    const end = start - 1 + body.length;
    let out = body.join("\n");
    // Only a single very long line can still be over the limit here.
    if (out.length > MAX_CHARS) out = `${out.slice(0, MAX_CHARS)}\n[line ${start} cut at ${MAX_CHARS} characters]`;
    if (body.length && end < lines.length) out += `\n[lines ${start}-${end} of ${lines.length}; call again with offset=${end + 1} for more]`;
    return out;
  },
};

export const writeFileTool: Tool = {
  kind: "write",
  spec: fsSpecs.write_file,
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
  kind: "write", // never overwrites, so it can always be moved back
  spec: fsSpecs.move_file,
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
  spec: fsSpecs.delete_file,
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
