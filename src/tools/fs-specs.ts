import type { ToolSpec } from "../core/types.js";

// What the model sees. Shared by the Node tools (CLI, tests) and the desktop app,
// whose implementations live in src-tauri/src/fs_tools.rs.
export const MAX_LINES = 400;
export const MAX_CHARS = 40_000;
export const MAX_FILE_BYTES = 20_000_000;
export const MAX_ENTRIES = 500;

export const fsSpecs = {
  list_dir: {
    name: "list_dir",
    description: "List what is in a folder. Folders end with '/'.",
    input_schema: {
      type: "object",
      properties: { path: { type: "string", description: "Default '.', the workspace." } },
    },
  },
  read_file: {
    name: "read_file",
    description: `Read a text file. The desktop app also reads Word (docx), Excel (xlsx) and PDF files. Returns at most ${MAX_LINES} lines or ${MAX_CHARS} characters; use offset to page through longer files.`,
    input_schema: {
      type: "object",
      properties: {
        path: { type: "string" },
        offset: { type: "integer", description: "1-based line to start from; for a PDF, the page. Default 1." },
      },
      required: ["path"],
    },
  },
  write_file: {
    name: "write_file",
    description: "Create or overwrite a text file. Parent folders are created as needed.",
    input_schema: {
      type: "object",
      properties: { path: { type: "string" }, content: { type: "string" } },
      required: ["path", "content"],
    },
  },
  move_file: {
    name: "move_file",
    description: "Move or rename a file or folder. Parent folders of the destination are created as needed. Never overwrites.",
    input_schema: {
      type: "object",
      properties: {
        from: { type: "string" },
        to: { type: "string", description: "Full destination path including the file name, not just a folder." },
      },
      required: ["from", "to"],
    },
  },
  delete_file: {
    name: "delete_file",
    description: "Delete one file. Folders are not deleted.",
    input_schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
  },
} satisfies Record<string, ToolSpec>;
