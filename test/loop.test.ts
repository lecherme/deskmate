import { access, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { INTERJECT_NOTE, PLAN_NOTE, runAgent } from "../src/core/loop.js";
import { ToolError, type Tool } from "../src/core/tools.js";
import type { ContentBlock, ModelClient, ModelRequest, ModelResponse } from "../src/core/types.js";
import { fsTools } from "../src/tools/fs.js";
import { show, type Entry } from "../ui/transcript.js";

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

  it("hands each tool the file the user was asked about, as it was before earlier steps ran", async () => {
    // One slot that holds a file; `swap` puts another one there.
    let there: string | null = "junk";
    const runs: unknown[] = [];
    const spec = (name: string) => ({ name, description: "", input_schema: { type: "object" } }) as Tool["spec"];
    const swap: Tool = { kind: "write", spec: spec("swap"), run: async () => ((there = "thesis"), "ok") };
    const del: Tool = {
      kind: "destructive", spec: spec("del"), snapshot: async () => there,
      run: async (_input, _ctx, approved) => {
        runs.push(approved);
        if (approved !== there) throw new ToolError("CHANGED", "another file");
        return "ok";
      },
    };
    const { model, requests } = scripted([call("1", "swap", {}), call("2", "del", {})], [call("3", "del", {})], [text("done")]);
    let asked = 0;
    await runAgent({
      model, tools: [swap, del], system: "s", task: "t", ctx: { workspace: "" },
      approve: async (calls) => (asked++, calls.map(() => true)),
    });
    expect(runs).toEqual(["junk", "thesis"]);
    expect(JSON.stringify(requests[1].messages.at(-1))).toContain("CHANGED");
    expect(asked).toBe(2);
  });

  it("runs only what the user agreed to when the model repeats or leaves out call ids", async () => {
    for (const ids of [["x", "x", "x-2"], ["", "", ""], [undefined, "x", "x"]]) {
      for (const agreed of [0, 1, 2]) {
        const runs: unknown[] = [];
        const del: Tool = {
          kind: "destructive",
          spec: { name: "del", description: "", input_schema: { type: "object" } } as Tool["spec"],
          snapshot: async (input: any) => `was ${input.n}`,
          run: async (input: any, _ctx, approved) => (runs.push([input.n, approved]), "ok"),
        };
        const { model, requests } = scripted(ids.map((id, n) => call(id as string, "del", { n })), [text("done")]);
        const asked: string[] = [];
        await runAgent({
          model, tools: [del], system: "s", task: "t", ctx: { workspace: "" },
          approve: async (calls) => (asked.push(...calls.map((c) => c.id)), calls.map((_, i) => i === agreed)),
        });
        expect(runs).toEqual([[agreed, `was ${agreed}`]]);
        // The card, the chat and the API all go by id, so what is kept must be unique and match.
        const [sent, results] = requests[1].messages.slice(-2).map((m) => m.content as any[]);
        const kept = sent.map((b) => b.id);
        expect(new Set(kept).size).toBe(3);
        expect(kept.every(Boolean)).toBe(true);
        expect(asked).toEqual(kept);
        expect(results.map((b) => b.tool_use_id)).toEqual(kept);
      }
    }
  });

  it("continues from history without changing it", async () => {
    const workspace = await ws();
    const first = await runAgent({ model: scripted([text("hi")]).model, tools: [], system: "s", task: "a", ctx: { workspace } });
    const { model, requests } = scripted([text("again")]);
    const added: unknown[] = [];
    const r = await runAgent({
      model, tools: [], system: "s", task: "b", history: first.messages, ctx: { workspace }, onMessage: (m) => added.push(m),
    });
    expect(added).toEqual(r.messages.slice(2));

    expect(requests[0].messages.map((m) => m.role)).toEqual(["user", "assistant", "user"]);
    expect(first.messages).toHaveLength(2);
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
      kind: "read",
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

describe("approval for destructive tools", () => {
  const del = call("d1", "delete_file", { path: "notes.txt" });

  it("refuses destructive calls when no approver is given", async () => {
    const workspace = await ws();
    const { model, requests } = scripted([del], [text("ok")]);
    await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace } });

    const [result] = requests[1].messages.at(-1)!.content as any[];
    expect(JSON.parse(result.content).error.code).toBe("DENIED");
    await access(path.join(workspace, "notes.txt"));
  });

  it("asks the approver with the call and runs it on yes", async () => {
    const workspace = await ws();
    const asked: unknown[] = [];
    const { model } = scripted([del], [text("ok")]);
    await runAgent({
      model, tools: fsTools, system: "s", task: "x", ctx: { workspace },
      approve: async (cs) => cs.map((c) => (asked.push(c), true)),
    });

    expect(asked).toEqual([{ id: "d1", name: "delete_file", input: { path: "notes.txt" } }]);
    await expect(access(path.join(workspace, "notes.txt"))).rejects.toThrow();
  });

  it("asks before overwriting a file, but not before creating one", async () => {
    const workspace = await ws();
    const asked: any[] = [];
    const { model, requests } = scripted(
      [call("w1", "write_file", { path: "new.txt", content: "n" }), call("w2", "write_file", { path: "notes.txt", content: "changed" })],
      [text("ok")],
    );
    await runAgent({
      model, tools: fsTools, system: "s", task: "x", ctx: { workspace },
      approve: async (cs) => cs.map((c) => (asked.push(c.input), false)),
    });

    expect(asked.map((i) => i.path)).toEqual(["notes.txt"]);
    expect(await readFile(path.join(workspace, "new.txt"), "utf8")).toBe("n");
    expect(await readFile(path.join(workspace, "notes.txt"), "utf8")).toBe("hello");
    const results = requests[1].messages.at(-1)!.content as any[];
    expect(JSON.parse(results[1].content).error.code).toBe("DENIED");
  });

  it("asks once per turn and applies each answer to its own call", async () => {
    const workspace = await ws();
    await writeFile(path.join(workspace, "b.txt"), "B");
    let asked = 0;
    const { model } = scripted(
      [call("b", "delete_file", { path: "b.txt" }), call("l", "list_dir", {}), call("d", "delete_file", { path: "notes.txt" })],
      [text("ok")],
    );
    await runAgent({
      model, tools: fsTools, system: "s", task: "x", ctx: { workspace },
      approve: async (cs) => (asked++, cs.map((c) => c.id === "b")),
    });

    expect(asked).toBe(1);
    await expect(access(path.join(workspace, "b.txt"))).rejects.toThrow();
    await access(path.join(workspace, "notes.txt"));
  });

  it("moves without asking, but asks when a write would overwrite the moved file", async () => {
    const workspace = await ws();
    const asked: string[][] = [];
    const { model } = scripted(
      [call("m", "move_file", { from: "notes.txt", to: "new.txt" }), call("w", "write_file", { path: "new.txt", content: "lost" })],
      [text("ok")],
    );
    await runAgent({
      model, tools: fsTools, system: "s", task: "x", ctx: { workspace },
      approve: async (cs) => (asked.push(cs.map((c) => c.id)), cs.map(() => false)),
    });

    expect(asked).toEqual([["w"]]);
    expect(await readFile(path.join(workspace, "new.txt"), "utf8")).toBe("hello");
  });

  it("does not ask for read-only tools", async () => {
    const workspace = await ws();
    let asked = 0;
    const { model } = scripted([call("t1", "list_dir", {})], [text("ok")]);
    await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, approve: async (cs) => (asked++, cs.map(() => true)) });
    expect(asked).toBe(0);
  });
});

describe("replies cut off by the token limit", () => {
  it("runs the complete calls and refuses the unfinished last one", async () => {
    const workspace = await ws();
    const { model, requests } = scripted(
      {
        content: [call("a", "write_file", { path: "a.txt", content: "whole" }), call("b", "write_file", { path: "b.txt", content: "hal" })],
        stopReason: "max_tokens",
      },
      [text("ok")],
    );
    const r = await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace } });

    expect(r.status).toBe("done");
    expect(await readFile(path.join(workspace, "a.txt"), "utf8")).toBe("whole");
    await expect(access(path.join(workspace, "b.txt"))).rejects.toThrow();
    const results = requests[1].messages.at(-1)!.content as any[];
    expect(results.map((b) => b.tool_use_id)).toEqual(["a", "b"]);
    expect(JSON.parse(results[1].content).error.code).toBe("CUT_OFF");
  });
});

describe("plan mode", () => {
  it("says so in the task and leaves the prompt and tools alone, so the cached prefix stays valid", async () => {
    const workspace = await ws();
    const { model, requests } = scripted([text("plan: ...")]);
    await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, mode: "plan" });

    expect(requests[0].tools).toHaveLength(fsTools.length);
    expect(requests[0].system).toBe("s");
    expect(requests[0].messages[0].content).toBe(`${PLAN_NOTE}x`);
  });

  it("refuses a write even if the model calls it anyway", async () => {
    const workspace = await ws();
    const { model, requests } = scripted([call("w", "write_file", { path: "a.txt", content: "x" })], [text("ok")]);
    await runAgent({
      model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, mode: "plan", approve: async (cs) => cs.map(() => true),
    });

    const [result] = requests[1].messages.at(-1)!.content as any[];
    expect(JSON.parse(result.content).error.code).toBe("PLAN_MODE");
    await expect(access(path.join(workspace, "a.txt"))).rejects.toThrow();
  });
});

describe("loop guard", () => {
  const same = (i: number) => [call(`t${i}`, "read_file", { path: "notes.txt" })];

  it("warns on the 3rd identical turn and stops on the 5th", async () => {
    const workspace = await ws();
    const { model, requests } = scripted(...[1, 2, 3, 4, 5].map(same));
    const r = await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace } });

    expect(r.status).toBe("loop");
    expect(r.steps).toBe(5);
    const userTurns = (i: number) => requests[i].messages.at(-1)!.content as any[];
    expect(userTurns(2).some((b) => b.type === "text")).toBe(false);
    expect(userTurns(3).at(-1)).toMatchObject({ type: "text", text: expect.stringContaining("3 times in a row") });
  });

  it("ignores ids and key order, and does not flag alternating calls", async () => {
    const workspace = await ws();
    const a = (i: number) => [call(`a${i}`, "read_file", { path: "notes.txt", offset: 1 })];
    const a2 = (i: number) => [call(`b${i}`, "read_file", { offset: 1, path: "notes.txt" })];
    const b = (i: number) => [call(`c${i}`, "list_dir", {})];

    const alt = await runAgent({
      model: scripted(a(1), b(1), a(2), b(2), a(3), b(3), [text("done")]).model,
      tools: fsTools, system: "s", task: "x", ctx: { workspace },
    });
    expect(alt.status).toBe("done");

    const reordered = await runAgent({
      model: scripted(a(1), a2(2), a(3), a2(4), a(5)).model,
      tools: fsTools, system: "s", task: "x", ctx: { workspace },
    });
    expect(reordered.status).toBe("loop");
  });
});

describe("stopping", () => {
  it("skips tools that haven't started and tells the model which", async () => {
    const workspace = await ws();
    const stop = new AbortController();
    const first: Tool = { kind: "read", spec: { name: "first", description: "", input_schema: { type: "object" } }, run: async () => (stop.abort(), "ran") };
    const { model, requests } = scripted([call("a", "first", {}), call("d", "delete_file", { path: "notes.txt" })]);
    const r = await runAgent({
      model, tools: [first, ...fsTools], system: "s", task: "x", ctx: { workspace }, signal: stop.signal,
      approve: async (cs) => cs.map(() => true),
    });

    expect(r.status).toBe("stopped");
    expect(requests).toHaveLength(1);
    const results = r.messages.at(-1)!.content as any[];
    expect(results[0].content).toBe("ran");
    expect(JSON.parse(results[1].content).error.code).toBe("STOPPED");
    await access(path.join(workspace, "notes.txt"));
  });

  it.each(["needsApproval", "snapshot", "approve"])("doesn't run a tool when the user stops during %s", async (at) => {
    const stop = new AbortController();
    let ran = false;
    let checks = 0;
    const tool: Tool = {
      kind: "write", spec: { name: "w", description: "", input_schema: { type: "object" } },
      // Needs approval only the second time, so the question comes right before running it.
      needsApproval: async () => {
        if (++checks < 2) return false;
        if (at === "needsApproval") stop.abort();
        return at !== "needsApproval";
      },
      snapshot: async () => (at === "snapshot" && stop.abort(), "id"),
      run: async () => ((ran = true), "ran"),
    };
    const r = await runAgent({
      model: scripted([call("a", "w", {})]).model, tools: [tool], system: "s", task: "x", ctx: { workspace: "" }, signal: stop.signal,
      approve: async (cs) => (at === "approve" && stop.abort(), cs.map(() => true)),
    });

    expect(ran).toBe(false);
    expect(r.status).toBe("stopped");
    expect(JSON.parse((r.messages.at(-1)!.content as any[])[0].content).error.code).toBe("STOPPED");
  });

  it("reports a cancelled model request as stopped, not as an error", async () => {
    const workspace = await ws();
    const stop = new AbortController();
    const model: ModelClient = { complete: async () => { stop.abort(); throw new Error("cancelled"); } };
    const r = await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, signal: stop.signal });
    expect(r.status).toBe("stopped");
  });
});

describe("messages sent while it works", () => {
  const del = call("d", "delete_file", { path: "notes.txt" });

  it("holds back changes not yet started, still runs reads, and passes the message on", async () => {
    const workspace = await ws();
    const inbox: string[] = [];
    const first: Tool = { kind: "write", spec: { name: "first", description: "", input_schema: { type: "object" } }, run: async () => (inbox.push("keep notes"), "ran") };
    const { model, requests } = scripted([call("a", "first", {}), call("r", "read_file", { path: "notes.txt" }), del], [text("ok")]);
    const r = await runAgent({
      model, tools: [first, ...fsTools], system: "s", task: "x", ctx: { workspace }, inbox, approve: async (cs) => cs.map(() => true),
    });

    expect(r.status).toBe("done");
    expect(inbox).toEqual([]);
    const sent = requests[1].messages.at(-1)!.content as any[];
    expect(sent.slice(0, 2).map((b) => b.content)).toEqual(["ran", "hello"]);
    expect(JSON.parse(sent[2].content).error.code).toBe("INTERRUPTED");
    expect(sent[3]).toEqual({ type: "text", text: `${INTERJECT_NOTE}keep notes` });
    await access(path.join(workspace, "notes.txt"));

    const entries: Entry[] = [];
    for (const m of r.messages) show(entries, m, []);
    expect(entries.filter((e) => e.kind === "user").map((e: any) => e.text)).toEqual(["x", "keep notes"]);
  });

  it("does not ask about calls the model chose before seeing the message", async () => {
    const workspace = await ws();
    const inbox = ["keep notes"];
    let asked = 0;
    const { model } = scripted([del], [text("ok")]);
    await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, inbox, approve: async (cs) => (asked++, cs.map(() => true)) });
    expect(asked).toBe(0);
    await access(path.join(workspace, "notes.txt"));
  });

  it("treats typing instead of answering the approval question as interrupted, not denied", async () => {
    const workspace = await ws();
    const inbox: string[] = [];
    const { model, requests } = scripted([del], [text("ok")]);
    await runAgent({
      model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, inbox, approve: async (cs) => (inbox.push("wait"), cs.map(() => false)),
    });
    const [result] = requests[1].messages.at(-1)!.content as any[];
    expect(JSON.parse(result.content).error.code).toBe("INTERRUPTED");
  });

  it("keeps going when the message arrives during the final answer, still in plan mode", async () => {
    const workspace = await ws();
    const { model, requests } = scripted([text("first")], [text("second")]);
    const r = await runAgent({ model, tools: fsTools, system: "s", task: "x", ctx: { workspace }, inbox: ["one", "two"], mode: "plan" });
    expect(r.text).toBe("second");
    expect(requests[1].messages.at(-1)).toEqual({ role: "user", content: `${PLAN_NOTE}one\ntwo` });
  });

  it("leaves the message in the inbox when the user stops", async () => {
    const workspace = await ws();
    const inbox: string[] = [];
    const stop = new AbortController();
    const first: Tool = { kind: "read", spec: { name: "first", description: "", input_schema: { type: "object" } }, run: async () => (inbox.push("hm"), stop.abort(), "ran") };
    const r = await runAgent({ model: scripted([call("a", "first", {})]).model, tools: [first], system: "s", task: "x", ctx: { workspace }, inbox, signal: stop.signal });
    expect(r.status).toBe("stopped");
    expect(inbox).toEqual(["hm"]);
  });
});
