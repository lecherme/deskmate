import { mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { runAgent } from "../src/core/loop.js";
import { ToolError, type Tool } from "../src/core/tools.js";
import type { ContentBlock, ModelClient, ModelRequest, ModelResponse } from "../src/core/types.js";
import { fsTools } from "../src/tools/fs.js";

// Replays canned responses and records every request it receives.
function scripted(...turns: Array<ContentBlock[] | Partial<ModelResponse> | Error>) {
  const requests: ModelRequest[] = [];
  const model: ModelClient = {
    async complete(req) {
      requests.push(structuredClone(req));
      const t = turns.shift();
      if (!t) throw new Error("script exhausted");
      if (t instanceof Error) throw t;
      const r = Array.isArray(t) ? { content: t } : t;
      return { content: r.content ?? [], stopReason: r.stopReason ?? "end_turn", usage: { input: 10, output: 5 } };
    },
  };
  return { model, requests };
}

const call = (id: string, name: string, input: unknown): ContentBlock => ({ type: "tool_use", id, name, input });
const text = (t: string): ContentBlock => ({ type: "text", text: t });

async function ws() {
  const dir = await mkdtemp(path.join(tmpdir(), "deskmate-"));
  await writeFile(path.join(dir, "notes.txt"), "hello");
  return dir;
}

describe("runAgent", () => {
  it("runs a tool, feeds the result back, and finishes", async () => {
    const workspace = await ws();
    const { model, requests } = scripted([call("t1", "read_file", { path: "notes.txt" })], [text("It says hello.")]);
    const r = await runAgent({ model, tools: fsTools, system: "s", task: "read notes", ctx: { workspace } });

    expect(r.status).toBe("done");
    expect(r.text).toBe("It says hello.");
    expect(r.steps).toBe(2);
    expect(r.usage).toEqual({ input: 20, output: 10 });
    const last = requests[1].messages.at(-1)!;
    expect(last.content).toEqual([{ type: "tool_result", tool_use_id: "t1", content: "hello" }]);
  });

  it("sends thinking blocks back unchanged on the next request", async () => {
    const workspace = await ws();
    const thinking = { type: "thinking", thinking: "check the file first", signature: "sig123" };
    const { model, requests } = scripted([thinking, call("t1", "list_dir", {})], [text("done")]);
    await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace } });

    expect(requests[1].messages[1]).toEqual({ role: "assistant", content: [thinking, call("t1", "list_dir", {})] });
  });

  it("turns unknown tools and ToolErrors into structured is_error results", async () => {
    const workspace = await ws();
    const failing: Tool = {
      spec: { name: "fails", description: "", input_schema: { type: "object" } },
      async run() {
        throw new ToolError("QUOTA", "out of quota", "try later");
      },
    };
    const { model, requests } = scripted([call("a", "nope", {}), call("b", "fails", {})], [text("ok")]);
    await runAgent({ model, tools: [failing], system: "s", task: "x", ctx: { workspace } });

    const results = requests[1].messages.at(-1)!.content as any[];
    expect(results.map((r) => r.is_error)).toEqual([true, true]);
    expect(JSON.parse(results[0].content).error.code).toBe("UNKNOWN_TOOL");
    expect(JSON.parse(results[1].content).error).toEqual({ code: "QUOTA", message: "out of quota", hint: "try later" });
  });

  it("stops with max_steps instead of looping forever", async () => {
    const workspace = await ws();
    const loop = Array.from({ length: 5 }, (_, i) => [call(`t${i}`, "list_dir", {})]);
    const { model } = scripted(...loop);
    const r = await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, maxSteps: 3 });
    expect(r.status).toBe("max_steps");
    expect(r.steps).toBe(3);
  });

  it("reports truncated output and model errors as their own statuses", async () => {
    const workspace = await ws();
    const t = await runAgent({
      model: scripted({ content: [text("half an ans")], stopReason: "max_tokens" }).model,
      tools: fsTools, system: "s", task: "x", ctx: { workspace },
    });
    expect(t.status).toBe("truncated");

    const e = await runAgent({ model: scripted(new Error("429")).model, tools: fsTools, system: "s", task: "x", ctx: { workspace } });
    expect(e.status).toBe("error");
    expect(e.error).toContain("429");
  });
});
