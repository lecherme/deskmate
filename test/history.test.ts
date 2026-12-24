import { expect, it } from "vitest";
import { repairHistory } from "../src/core/history.js";
import type { Message } from "../src/core/types.js";

const user = (content: Message["content"]): Message => ({ role: "user", content });
const call = (id: string): Message => ({ role: "assistant", content: [{ type: "tool_use", id, name: "list_dir", input: {} }] });
const result = (id: string) => user([{ type: "tool_result", tool_use_id: id, content: "ok" }]);
const done: Message = { role: "assistant", content: [{ type: "text", text: "done" }] };

it("leaves a complete conversation unchanged", () => {
  const ok = [user("a"), call("1"), result("1"), done];
  expect(repairHistory(ok)).toEqual(ok);
});

it("fills in results for tool calls that never finished, also in the middle", () => {
  const fixed = repairHistory([user("a"), call("1"), user("b"), done]);
  expect(fixed.map((m) => m.role)).toEqual(["user", "assistant", "user", "assistant", "user", "assistant"]);
  expect(fixed[2].content).toMatchObject([{ type: "tool_result", tool_use_id: "1", is_error: true }]);
});

it("always ends on the assistant, so the next user message is valid, and is stable", () => {
  for (const cut of [[user("a")], [user("a"), call("1")], [user("a"), call("1"), result("1")]]) {
    const fixed = repairHistory(cut);
    expect(fixed.at(-1)!.role).toBe("assistant");
    expect(repairHistory(fixed)).toEqual(fixed);
  }
});
