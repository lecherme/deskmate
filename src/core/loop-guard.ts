import type { ToolUseBlock } from "./types.js";

// Detects the model repeating the exact same tool calls turn after turn.
// Only a consecutive streak counts: A/B/A/B is real work, and an identical call
// after something else ran (e.g. list_dir after a move) may see a new result.
export type LoopVerdict = "ok" | "warn" | "stop";

export class LoopGuard {
  private last = "";
  private streak = 0;

  constructor(private warnAt = 3, private stopAt = 5) {}

  check(calls: ToolUseBlock[]): LoopVerdict {
    const key = JSON.stringify(calls.map((c) => [c.name, sortKeys(c.input)]));
    this.streak = key === this.last ? this.streak + 1 : 1;
    this.last = key;
    if (this.streak >= this.stopAt) return "stop";
    if (this.streak >= this.warnAt) return "warn";
    return "ok";
  }

  get count() {
    return this.streak;
  }
}

function sortKeys(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(sortKeys);
  if (v === null || typeof v !== "object") return v;
  return Object.fromEntries(
    Object.keys(v)
      .sort()
      .map((k) => [k, sortKeys((v as Record<string, unknown>)[k])]),
  );
}
