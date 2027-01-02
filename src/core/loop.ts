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

export type RunStatus = "done" | "max_steps" | "truncated" | "error" | "bad_reply" | "loop" | "stopped";

// plan: inspect only, no file changes. craft: full tool set.
export type Mode = "plan" | "craft";

export type ApprovalRequest = { id: string; name: string; input: unknown };

// Asked before destructive tool calls, including overwriting a file. Gets all such calls
// of one model turn together and resolves one answer per call, in order; true lets it run.
export type Approver = (calls: ApprovalRequest[]) => Promise<boolean[]>;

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
  // Called with each message this run adds to the conversation, starting with the task.
  onMessage?: (m: Message) => void;
  // Aborting ends the run: tools that haven't started are skipped, and the model is told so.
  signal?: AbortSignal;
  // Messages the user sends while this runs. The caller adds to it; the loop empties it when it
  // passes them on. While any wait, tools that change files are held back, so the model can rethink.
  inbox?: string[];
};

export async function runAgent(opts: RunOptions): Promise<RunResult> {
  const { model, ctx, onEvent, signal, inbox = [] } = opts;
  const maxSteps = opts.maxSteps ?? 30;
  const plan = opts.mode === "plan";
  const byName = new Map(opts.tools.map((t) => [t.spec.name, t]));
  let guard = new LoopGuard();
  const messages: Message[] = [...(opts.history ?? [])];
  const push = (m: Message) => {
    messages.push(m);
    opts.onMessage?.(m);
  };
  push({ role: "user", content: plan ? PLAN_NOTE + opts.task : opts.task });
  const usage: Usage = { input: 0, output: 0 };
  let text = "";

  for (let step = 1; step <= maxSteps; step++) {
    if (signal?.aborted) return { status: "stopped", text, messages, steps: step - 1, usage };
    let res;
    try {
      res = await model.complete({
        system: opts.system,
        messages,
        tools: opts.tools.map((t) => t.spec),
        maxTokens: opts.maxTokens ?? 8192,
      });
    } catch (e) {
      if (signal?.aborted) return { status: "stopped", text, messages, steps: step, usage };
      return { status: "error", text, messages, steps: step, usage, error: String(e) };
    }
    if (!isWhole(res.content)) {
      return { status: signal?.aborted ? "stopped" : "bad_reply", text, messages, steps: step, usage };
    }
    usage.input += res.usage.input;
    usage.output += res.usage.output;
    // Keep every block, including thinking, exactly as the model sent it, apart from unusable call ids.
    const content = withUniqueIds(res.content);
    push({ role: "assistant", content });
    onEvent?.({ type: "assistant", content });

    text = content
      .filter((b): b is TextBlock => b.type === "text")
      .map((b) => b.text)
      .join("");
    const calls = content.filter((b): b is ToolUseBlock => b.type === "tool_use");

    if (calls.length === 0 && inbox.length && !signal?.aborted) {
      push({ role: "user", content: (plan ? PLAN_NOTE : "") + inbox.splice(0).join("\n") });
      continue;
    }
    if (calls.length === 0) {
      const status = res.stopReason === "max_tokens" ? "truncated" : "done";
      return { status, text, messages, steps: step, usage };
    }

    // Repeating a call after the user steps in isn't a loop.
    if (inbox.length) guard = new LoopGuard();
    const verdict = guard.check(calls);
    if (verdict === "stop") {
      return { status: "loop", text, messages, steps: step, usage, error: `same tool calls repeated ${guard.count} times` };
    }

    // Cut off by the token limit: the last call's arguments may be incomplete, such as half a file.
    const cut = res.stopReason === "max_tokens" ? calls.find((c) => c === content.at(-1)) : undefined;
    const whole = calls.filter((c) => c !== cut);
    const decided = inbox.length ? new Map<string, Decision>() : await askForAll(whole, byName, ctx, plan, opts.approve);
    const results: ContentBlock[] = [];
    for (const call of calls) {
      const result = call === cut ? cutOff(call) : await runTool(byName.get(call.name), call, ctx, plan, opts.approve, decided, signal, inbox);
      results.push(result);
      onEvent?.({ type: "tool_result", name: call.name, result });
    }
    if (verdict === "warn") {
      results.push({
        type: "text",
        text: `[deskmate] You have made the same tool calls ${guard.count} times in a row and got the same kind of result. Do not repeat them. Try a different approach, or stop and tell the user what is blocking you.`,
      });
    }
    // After a stop they stay in the inbox, so the caller can give them back to the user.
    if (inbox.length && !signal?.aborted) results.push({ type: "text", text: INTERJECT_NOTE + inbox.splice(0).join("\n") });
    push({ role: "user", content: results });
  }
  return { status: "max_steps", text, messages, steps: maxSteps, usage };
}

// Goes in front of the task. The system prompt and the tool list stay the same in both modes,
// so switching doesn't lose the cached prefix; runTool is what blocks changes.
export const PLAN_NOTE =
  "[deskmate] Plan mode, for this message only: you can look at files, but every tool that changes them is blocked, so don't call those. Look at what you need, then reply with a short, concrete plan in plain language: which files change and how, and which get deleted or overwritten. The user has a button to start it, so don't ask for permission. If the message is only a question, just answer it.\n\n";

// Goes in front of what the user said mid-run; the chat finds those messages by it.
export const INTERJECT_NOTE =
  "[deskmate] The user sent this while you were working. Steps marked INTERRUPTED were not run. Follow the new message, and carry on with the rest of the task unless it says otherwise.\n\n";

// A broken reply never joins the conversation: nothing here could use it, and the API would
// reject every later request that contains it.
function isWhole(content: unknown): content is ContentBlock[] {
  return Array.isArray(content) && content.every((b) =>
    typeof b?.type === "string" &&
    (b.type !== "text" || typeof b.text === "string") &&
    (b.type !== "tool_use" || (typeof b.name === "string" && b.name !== "")));
}

// Approvals, results and the chat all find a call by its id. If two calls shared one, the user's
// yes to one would count for the other, so a missing or repeated id is replaced by a new one.
function withUniqueIds(content: ContentBlock[]): ContentBlock[] {
  const sent = new Set(content.map((b) => (b as ToolUseBlock).id));
  const used = new Set<string>();
  return content.map((b) => {
    if (b.type !== "tool_use") return b;
    const c = b as ToolUseBlock;
    let id = c.id;
    for (let n = 2; !id || used.has(id) || (id !== c.id && sent.has(id)); n++) id = `${c.id || "call"}-${n}`;
    used.add(id);
    return id === c.id ? c : { ...c, id };
  });
}

async function needsApproval(tool: Tool, call: ToolUseBlock, ctx: ToolContext): Promise<boolean> {
  return tool.kind === "destructive" || !!(await tool.needsApproval?.(call.input, ctx));
}

// The user's answer, and which file it was about (see Tool.snapshot).
type Decision = { ok: boolean; file?: string | null };

const request = (c: ToolUseBlock): ApprovalRequest => ({ id: c.id, name: c.name, input: c.input });

// One question for everything in this turn that needs approval. Returns call id -> decision.
async function askForAll(
  calls: ToolUseBlock[],
  byName: Map<string, Tool>,
  ctx: ToolContext,
  plan: boolean,
  approve: Approver | undefined,
): Promise<Map<string, Decision>> {
  const asking: ToolUseBlock[] = [];
  const files: (string | null | undefined)[] = [];
  for (const call of calls) {
    const tool = byName.get(call.name);
    if (!tool || (plan && tool.kind !== "read")) continue;
    // A failing check isn't approval: runTool repeats it and reports the error.
    try {
      if (!(await needsApproval(tool, call, ctx))) continue;
      files.push(await tool.snapshot?.(call.input, ctx));
      asking.push(call);
    } catch {}
  }
  if (asking.length === 0) return new Map();
  const answers = (await approve?.(asking.map(request))) ?? [];
  return new Map(asking.map((c, i) => [c.id, { ok: answers[i] === true, file: files[i] }]));
}

const failure = (call: ToolUseBlock, code: string, message: string, hint?: string): ToolResultBlock => ({
  type: "tool_result",
  tool_use_id: call.id,
  is_error: true,
  content: JSON.stringify({ error: { code, message, ...(hint && { hint }) } }),
});

const cutOff = (call: ToolUseBlock) =>
  failure(call, "CUT_OFF", `Your reply hit the length limit, so ${call.name} was incomplete and was not run`, "Send it again with less text, or split it into several files.");

async function runTool(
  tool: Tool | undefined,
  call: ToolUseBlock,
  ctx: ToolContext,
  plan: boolean,
  approve: Approver | undefined,
  decided: Map<string, Decision>,
  signal: AbortSignal | undefined,
  inbox: string[],
): Promise<ToolResultBlock> {
  const fail = (code: string, message: string, hint?: string) => failure(call, code, message, hint);
  const stopped = () => fail("STOPPED", `The user stopped the run before ${call.name} started; nothing was done`);
  if (signal?.aborted) return stopped();
  if (!tool) return fail("UNKNOWN_TOOL", `No tool named ${call.name}`, "Use one of the listed tools.");
  if (plan && tool.kind !== "read") {
    return fail("PLAN_MODE", `${call.name} changes files and is not allowed in Plan mode`, "Describe this step in your plan instead.");
  }
  const held = () => fail("INTERRUPTED", `The user sent a new message before ${call.name} started; nothing was done`, "Read the message, then call it again only if it still fits.");
  if (inbox.length && tool.kind !== "read") return held();
  try {
    // Checked again here: an earlier call in this turn may have created the file this one overwrites.
    let decision = decided.get(call.id);
    if (!decision && (await needsApproval(tool, call, ctx))) {
      const file = await tool.snapshot?.(call.input, ctx);
      decision = { ok: (await approve?.([request(call)]))?.[0] === true, file };
    }
    // The user may have pressed stop during the checks above, or typed instead of answering.
    if (signal?.aborted) return stopped();
    if (inbox.length && tool.kind !== "read") return held();
    if (decision?.ok === false) {
      return fail("DENIED", `The user did not approve ${call.name}`, "Do not retry the same call. Continue without it or ask the user.");
    }
    return { type: "tool_result", tool_use_id: call.id, content: await tool.run(call.input, ctx, decision?.file) };
  } catch (e) {
    if (e instanceof ToolError) return fail(e.code, e.message, e.hint);
    return fail("TOOL_FAILED", e instanceof Error ? e.message : String(e));
  }
}
