import { LoopGuard } from "./loop-guard.js";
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

export type RunStatus = "done" | "max_steps" | "truncated" | "error" | "loop";

// plan: inspect only, no file changes. craft: full tool set.
export type Mode = "plan" | "craft";

// Asked before every destructive tool call, including overwriting a file. Resolve true to let it run.
export type Approver = (call: { name: string; input: unknown }) => Promise<boolean>;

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
  // Messages from earlier turns, to continue a conversation.
  history?: Message[];
  ctx: ToolContext;
  maxSteps?: number;
  maxTokens?: number;
  mode?: Mode;
  // Without an approver, destructive calls are refused.
  approve?: Approver;
  onEvent?: (e: AgentEvent) => void;
};

export async function runAgent(opts: RunOptions): Promise<RunResult> {
  const { model, ctx, onEvent } = opts;
  const maxSteps = opts.maxSteps ?? 30;
  const plan = opts.mode === "plan";
  const tools = plan ? opts.tools.filter((t) => t.kind === "read") : opts.tools;
  const system = plan ? `${opts.system}\n\n${PLAN_NOTE}` : opts.system;
  const byName = new Map(opts.tools.map((t) => [t.spec.name, t]));
  const guard = new LoopGuard();
  const messages: Message[] = [...(opts.history ?? []), { role: "user", content: opts.task }];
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

    const verdict = guard.check(calls);
    if (verdict === "stop") {
      return { status: "loop", text, messages, steps: step, usage, error: `same tool calls repeated ${guard.count} times` };
    }

    const results: ContentBlock[] = [];
    for (const call of calls) {
      const result = await runTool(byName.get(call.name), call, ctx, plan, opts.approve);
      results.push(result);
      onEvent?.({ type: "tool_result", name: call.name, result });
    }
    if (verdict === "warn") {
      results.push({
        type: "text",
        text: `[deskmate] You have made the same tool calls ${guard.count} times in a row and got the same kind of result. Do not repeat them. Try a different approach, or stop and tell the user what is blocking you.`,
      });
    }
    messages.push({ role: "user", content: results });
  }
  return { status: "max_steps", text, messages, steps: maxSteps, usage };
}

const PLAN_NOTE =
  "You are in Plan mode: you can look at files but not change them. Investigate, then reply with a concrete step-by-step plan for the user to approve.";

async function runTool(
  tool: Tool | undefined,
  call: ToolUseBlock,
  ctx: ToolContext,
  plan: boolean,
  approve: Approver | undefined,
): Promise<ToolResultBlock> {
  const fail = (code: string, message: string, hint?: string): ToolResultBlock => ({
    type: "tool_result",
    tool_use_id: call.id,
    is_error: true,
    content: JSON.stringify({ error: { code, message, ...(hint && { hint }) } }),
  });
  if (!tool) return fail("UNKNOWN_TOOL", `No tool named ${call.name}`, "Use one of the listed tools.");
  if (plan && tool.kind !== "read") {
    return fail("PLAN_MODE", `${call.name} changes files and is not allowed in Plan mode`, "Describe this step in your plan instead.");
  }
  try {
    const ask = tool.kind === "destructive" || (await tool.needsApproval?.(call.input, ctx));
    if (ask && !(await approve?.({ name: call.name, input: call.input }))) {
      return fail("DENIED", `The user did not approve ${call.name}`, "Do not retry the same call. Continue without it or ask the user.");
    }
    return { type: "tool_result", tool_use_id: call.id, content: await tool.run(call.input, ctx) };
  } catch (e) {
    if (e instanceof ToolError) return fail(e.code, e.message, e.hint);
    return fail("TOOL_FAILED", e instanceof Error ? e.message : String(e));
  }
}
