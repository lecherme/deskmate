import type { ContentBlock, Message, ToolResultBlock, ToolUseBlock } from "./types.js";

const blocks = (m: Message | undefined): ContentBlock[] => (m && typeof m.content !== "string" ? m.content : []);

// Makes a conversation valid to continue. A turn that was cut short (error, loop, app closed)
// can leave tool calls without results, or two user messages in a row; the API rejects both.
export function repairHistory(messages: Message[]): Message[] {
  const out: Message[] = [];
  const stopped = () => out.push({ role: "assistant", content: [{ type: "text", text: "[Stopped before finishing.]" }] });

  for (let i = 0; i < messages.length; i++) {
    const m = messages[i];
    if (m.role === "user" && out.at(-1)?.role === "user") stopped();
    out.push(m);
    if (m.role !== "assistant") continue;

    const calls = blocks(m).filter((b): b is ToolUseBlock => b.type === "tool_use");
    const next = messages[i + 1];
    const answered = blocks(next?.role === "user" ? next : undefined).some((b) => b.type === "tool_result");
    if (calls.length && !answered) {
      out.push({
        role: "user",
        content: calls.map((c): ToolResultBlock => ({
          type: "tool_result",
          tool_use_id: c.id,
          is_error: true,
          content: JSON.stringify({ error: { code: "INTERRUPTED", message: "Stopped before the result was recorded; it may or may not have run" } }),
        })),
      });
    }
  }
  if (out.at(-1)?.role === "user") stopped();
  return out;
}
