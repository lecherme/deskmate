import type { ToolSpec } from "./types.js";

export type ToolContext = { workspace: string };

export interface Tool {
  spec: ToolSpec;
  run(input: any, ctx: ToolContext): Promise<string>;
}

// A tool failure the model can act on: a stable code plus a hint for what to try next.
export class ToolError extends Error {
  constructor(public code: string, message: string, public hint?: string) {
    super(message);
  }
}
