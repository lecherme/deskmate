import { ToolError, type Tool, type ToolContext } from "./tools.js";
import type {
  ContentBlock,
  Message,
  ModelClient,
  TextBlock,
  ToolResultBlock,
  ToolUseBlock,
  Usage,
} from "./types.js";

export type RunStatus = "done" | "max_steps" | "truncated" | "error";

export type AgentEvent =
  | { type: "assistant"; content: ContentBlock[] }
  | { type: "tool_result"; name: string; result: ToolResultBlock };

export type RunResult = {
  status: RunStatus;
  text: string;
  messages: Message[];
  steps: number;
  usage: Usage;
  error?: string;
};

export type RunOptions = {
  model: ModelClient;
  tools: Tool[];
  system: string;
  task: string;
  ctx: ToolContext;
  maxSteps?: number;
  maxTokens?: number;
  onEvent?: (e: AgentEvent) => void;
};

export async function runAgent(opts: RunOptions): Promise<RunResult> {
  const { model, tools, system, ctx, onEvent } = opts;
  const maxSteps = opts.maxSteps ?? 30;
  const byName = new Map(tools.map((t) => [t.spec.name, t]));
  const messages: Message[] = [{ role: "user", content: opts.task }];
  const usage: Usage = { input: 0, output: 0 };
  let text = "";

  for (let step = 1; step <= maxSteps; step++) {
    let res;
    try {
      res = await model.complete({
        system,
        messages,
        tools: tools.map((t) => t.spec),
        maxTokens: opts.maxTokens ?? 8192,
      });
    } catch (e) {
      return { status: "error", text, messages, steps: step, usage, error: String(e) };
    }
    usage.input += res.usage.input;
    usage.output += res.usage.output;
    // Keep every block, including thinking, exactly as the model sent it.
    messages.push({ role: "assistant", content: res.content });
    onEvent?.({ type: "assistant", content: res.content });

    text = res.content
      .filter((b): b is TextBlock => b.type === "text")
      .map((b) => b.text)
      .join("");
    const calls = res.content.filter((b): b is ToolUseBlock => b.type === "tool_use");

    if (calls.length === 0) {
      const status = res.stopReason === "max_tokens" ? "truncated" : "done";
      return { status, text, messages, steps: step, usage };
    }

    const results: ToolResultBlock[] = [];
    for (const call of calls) {
      const result = await runTool(byName.get(call.name), call, ctx);
      results.push(result);
      onEvent?.({ type: "tool_result", name: call.name, result });
    }
    messages.push({ role: "user", content: results });
  }
  return { status: "max_steps", text, messages, steps: maxSteps, usage };
}

async function runTool(tool: Tool | undefined, call: ToolUseBlock, ctx: ToolContext): Promise<ToolResultBlock> {
  const fail = (code: string, message: string, hint?: string): ToolResultBlock => ({
    type: "tool_result",
    tool_use_id: call.id,
    is_error: true,
    content: JSON.stringify({ error: { code, message, ...(hint && { hint }) } }),
  });
  if (!tool) return fail("UNKNOWN_TOOL", `No tool named ${call.name}`, "Use one of the listed tools.");
  try {
    return { type: "tool_result", tool_use_id: call.id, content: await tool.run(call.input, ctx) };
  } catch (e) {
    if (e instanceof ToolError) return fail(e.code, e.message, e.hint);
    return fail("TOOL_FAILED", e instanceof Error ? e.message : String(e));
  }
}
