// Connects the shared agent loop to the Rust side: tools and model calls go through invoke().
import { invoke } from "@tauri-apps/api/core";
import { runAgent, type AgentEvent, type Approver } from "../src/core/loop.js";
import { ToolError, type Tool, type ToolKind } from "../src/core/tools.js";
import type { ContentBlock, Message, ModelClient, ToolSpec } from "../src/core/types.js";
import { fsSpecs } from "../src/tools/fs-specs.js";

// Rust rejects with {code, message, hint}; Tauri itself rejects with a string when arguments are missing.
async function call<T>(cmd: string, input: any): Promise<T> {
  try {
    return await invoke<T>(cmd, input);
  } catch (e: any) {
    if (e?.code) throw new ToolError(e.code, e.message, e.hint ?? undefined);
    throw new ToolError("INVALID_INPUT", String(e), "Check the tool's required parameters.");
  }
}

const tool = (kind: ToolKind, spec: ToolSpec): Tool => ({ kind, spec, run: (input) => call<string>(spec.name, input) });

export const tools: Tool[] = [
  tool("read", fsSpecs.list_dir),
  tool("read", fsSpecs.read_file),
  { ...tool("write", fsSpecs.write_file), needsApproval: (input) => call<boolean>("file_exists", { path: input.path }) },
  tool("destructive", fsSpecs.move_file),
  tool("destructive", fsSpecs.delete_file),
];

const model: ModelClient = {
  async complete(req) {
    const res = await invoke<any>("complete", {
      body: {
        model: "MiniMax-M3",
        system: req.system,
        max_tokens: req.maxTokens,
        messages: req.messages,
        tools: req.tools,
      },
    });
    return {
      content: res.content as ContentBlock[],
      stopReason: res.stop_reason,
      usage: { input: res.usage.input_tokens, output: res.usage.output_tokens },
    };
  },
};

const SYSTEM =
  "You are deskmate, a helpful desktop assistant working inside the user's workspace folder. " +
  "Moving, deleting and overwriting files is confirmed by the user in the app, so just call the tool instead of asking first in text. " +
  "The user is not a programmer: be brief and plain. Always reply in the language of the user's latest message.";

export function runTask(task: string, history: Message[], approve: Approver, onEvent: (e: AgentEvent) => void) {
  // The Rust side owns the workspace path, so the tools here don't use ctx.
  return runAgent({ model, tools, system: SYSTEM, task, history, ctx: { workspace: "" }, approve, onEvent });
}
