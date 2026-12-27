import type { ToolSpec } from "./types.js";

export type ToolContext = { workspace: string };

// read: safe in Plan mode. write: changes files in a way that loses nothing (Craft only).
// destructive: can't be undone, so each call needs the user's approval.
export type ToolKind = "read" | "write" | "destructive";

export interface Tool {
  spec: ToolSpec;
  kind: ToolKind;
  // For tools that are only sometimes destructive, e.g. write_file on an existing file.
  needsApproval?(input: any, ctx: ToolContext): Promise<boolean>;
  // Identifies the file a call would destroy. Taken before the user is asked and handed to run(),
  // which must refuse if another file is there by then: approval is for that file, not its name.
  snapshot?(input: any, ctx: ToolContext): Promise<string | null>;
  run(input: any, ctx: ToolContext, approved?: string | null): Promise<string>;
}

// A tool failure the model can act on: a stable code plus a hint for what to try next.
export class ToolError extends Error {
  constructor(public code: string, message: string, public hint?: string) {
    super(message);
  }
}
