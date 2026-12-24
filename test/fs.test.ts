import { access, mkdir, mkdtemp, readFile, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { ToolError } from "../src/core/tools.js";
import { deleteFile, listDir, moveFile, readFileTool, resolveInWorkspace, writeFileTool } from "../src/tools/fs.js";

async function setup() {
  const base = await mkdtemp(path.join(tmpdir(), "deskmate-fs-"));
  const workspace = path.join(base, "ws");
  await mkdir(path.join(workspace, "docs"), { recursive: true });
  await writeFile(path.join(base, "secret.txt"), "nope");
  return { base, workspace, ctx: { workspace } };
}

const code = (p: Promise<unknown>) =>
  p.then(() => "resolved", (e) => (e instanceof ToolError ? e.code : `other: ${e}`));

describe("workspace path guard", () => {
  it("rejects ../ and absolute paths outside the workspace", async () => {
    const { workspace, base } = await setup();
    expect(await code(resolveInWorkspace(workspace, "../secret.txt"))).toBe("OUTSIDE_WORKSPACE");
    expect(await code(resolveInWorkspace(workspace, path.join(base, "secret.txt")))).toBe("OUTSIDE_WORKSPACE");
  });

  it("rejects escapes through a symlink, for reads and for new files", async () => {
    const { workspace, base, ctx } = await setup();
    await symlink(base, path.join(workspace, "link"));
    expect(await code(readFileTool.run({ path: "link/secret.txt" }, ctx))).toBe("OUTSIDE_WORKSPACE");
    expect(await code(writeFileTool.run({ path: "link/new.txt", content: "x" }, ctx))).toBe("OUTSIDE_WORKSPACE");
  });

  it("rejects a symlink to an outside file that doesn't exist yet", async () => {
    const { workspace, base, ctx } = await setup();
    await symlink(path.join(base, "new.txt"), path.join(workspace, "dangling"));
    expect(await code(writeFileTool.run({ path: "dangling", content: "x" }, ctx))).toBe("OUTSIDE_WORKSPACE");
    await expect(access(path.join(base, "new.txt"))).rejects.toThrow();
  });

  it("allows paths inside, including files that don't exist yet", async () => {
    const { workspace, ctx } = await setup();
    await writeFileTool.run({ path: "docs/sub/a.md", content: "hi" }, ctx);
    expect(await readFile(path.join(workspace, "docs/sub/a.md"), "utf8")).toBe("hi");
    expect(await listDir.run({ path: "docs" }, ctx)).toBe("sub/");
  });
});

describe("read_file", () => {
  it("pages long files and tells the model how to continue", async () => {
    const { workspace, ctx } = await setup();
    await writeFile(path.join(workspace, "long.txt"), Array.from({ length: 1000 }, (_, i) => `line ${i + 1}`).join("\n"));
    const first = await readFileTool.run({ path: "long.txt" }, ctx);
    expect(first).toContain("line 400");
    expect(first).not.toContain("line 401");
    expect(first).toContain("offset=401");
    expect(await readFileTool.run({ path: "long.txt", offset: 990 }, ctx)).toMatch(/line 990[\s\S]*line 1000$/);
  });

  it("limits long lines and hides dotfiles", async () => {
    const { workspace, ctx } = await setup();
    await writeFile(path.join(workspace, "one.txt"), "x".repeat(50_000));
    expect(await readFileTool.run({ path: "one.txt" }, ctx)).toMatch(/x\n\[line 1 cut at 40000 characters\]$/);
    await writeFile(path.join(workspace, ".env"), "KEY=1");
    expect(await code(readFileTool.run({ path: ".env" }, ctx))).toBe("HIDDEN");
    expect(await listDir.run({}, ctx)).not.toContain(".env");
  });

  it("gives actionable errors for missing files and directories", async () => {
    const { ctx } = await setup();
    expect(await code(readFileTool.run({ path: "missing.txt" }, ctx))).toBe("NOT_FOUND");
    expect(await code(readFileTool.run({ path: "docs" }, ctx))).toBe("IS_DIRECTORY");
  });
});

describe("move_file", () => {
  it("moves into new folders and renames", async () => {
    const { workspace, ctx } = await setup();
    await writeFile(path.join(workspace, "a.txt"), "A");
    expect(await moveFile.run({ from: "a.txt", to: "archive/2026/a.txt" }, ctx)).toContain("Moved");
    expect(await readFile(path.join(workspace, "archive/2026/a.txt"), "utf8")).toBe("A");
    await expect(access(path.join(workspace, "a.txt"))).rejects.toThrow();
  });

  it("never overwrites and reports missing sources", async () => {
    const { workspace, ctx } = await setup();
    await writeFile(path.join(workspace, "a.txt"), "A");
    await writeFile(path.join(workspace, "b.txt"), "B");
    expect(await code(moveFile.run({ from: "a.txt", to: "b.txt" }, ctx))).toBe("ALREADY_EXISTS");
    expect(await code(moveFile.run({ from: "a.txt", to: "docs" }, ctx))).toBe("ALREADY_EXISTS");
    expect(await readFile(path.join(workspace, "b.txt"), "utf8")).toBe("B");
    expect(await code(moveFile.run({ from: "nope.txt", to: "c.txt" }, ctx))).toBe("NOT_FOUND");
  });

  it("refuses to move files out of, or in from outside, the workspace", async () => {
    const { workspace, ctx } = await setup();
    await writeFile(path.join(workspace, "a.txt"), "A");
    expect(await code(moveFile.run({ from: "a.txt", to: "../a.txt" }, ctx))).toBe("OUTSIDE_WORKSPACE");
    expect(await code(moveFile.run({ from: "../secret.txt", to: "s.txt" }, ctx))).toBe("OUTSIDE_WORKSPACE");
    expect(await code(moveFile.run({ from: ".", to: "x" }, ctx))).toBe("INVALID");
  });
});

describe("delete_file", () => {
  it("deletes files but not folders or things outside", async () => {
    const { workspace, ctx } = await setup();
    await writeFile(path.join(workspace, "a.txt"), "A");
    await deleteFile.run({ path: "a.txt" }, ctx);
    await expect(access(path.join(workspace, "a.txt"))).rejects.toThrow();
    expect(await code(deleteFile.run({ path: "docs" }, ctx))).toBe("IS_DIRECTORY");
    expect(await code(deleteFile.run({ path: "a.txt" }, ctx))).toBe("NOT_FOUND");
    expect(await code(deleteFile.run({ path: "../secret.txt" }, ctx))).toBe("OUTSIDE_WORKSPACE");
  });
});
