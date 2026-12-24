// Manual runner: npm run agent -- --provider kimi --model <id> "整理 workspace 里的文件"
import { mkdir } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline/promises";
import { parseArgs } from "node:util";
import { runAgent, type Approver } from "./core/loop.js";
import { clientFor, PROVIDERS, type ProviderName } from "./core/model.js";
import { fsTools } from "./tools/fs.js";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    provider: { type: "string", default: "kimi" },
    model: { type: "string", default: process.env.DESKMATE_MODEL },
    // The agent's working folder, kept outside the code repo.
    workspace: { type: "string", default: path.join(homedir(), ".deskmate", "workspace") },
    mode: { type: "string", default: "craft" },
    // Approve every move/delete/overwrite without asking (for scripted runs).
    yes: { type: "boolean", default: false },
  },
});
const provider = values.provider as ProviderName;
if (!(provider in PROVIDERS)) throw new Error(`provider must be one of ${Object.keys(PROVIDERS).join(", ")}`);
if (!values.model) throw new Error("pass --model or set DESKMATE_MODEL");
const task = positionals.join(" ");
if (!task) throw new Error("give a task");
if (values.mode !== "plan" && values.mode !== "craft") throw new Error("--mode must be plan or craft");

const ask = async (name: string, input: unknown) => {
  if (values.yes) return true;
  // Don't dump the whole new file content into the prompt.
  const what = name === "write_file" ? `overwrite ${(input as { path: string }).path}` : `${name} ${JSON.stringify(input)}`;
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  const answer = await rl.question(`  ? allow ${what} [y/N] `);
  rl.close();
  return answer.trim().toLowerCase() === "y";
};
const approve: Approver = async (calls) => {
  const answers: boolean[] = [];
  for (const c of calls) answers.push(await ask(c.name, c.input));
  return answers;
};

await mkdir(values.workspace!, { recursive: true });
const result = await runAgent({
  model: clientFor(provider, values.model),
  tools: fsTools,
  system: "You are a helpful desktop assistant working inside the user's workspace folder. Reply in the user's language.",
  task,
  ctx: { workspace: values.workspace! },
  mode: values.mode,
  approve,
  onEvent: (e) => {
    if (e.type === "assistant") {
      for (const b of e.content) {
        if (b.type === "tool_use") console.log(`→ ${b.name} ${JSON.stringify(b.input)}`);
        else if (b.type === "thinking") console.log("· (thinking)");
      }
    } else {
      console.log(`  ${e.result.is_error ? "✗" : "✓"} ${e.result.content.slice(0, 200).replace(/\n/g, " ⏎ ")}`);
    }
  },
});
console.log(`\n${result.text}\n\n[${result.status} · ${result.steps} steps · ${result.usage.input} in / ${result.usage.output} out]`);
if (result.error) console.error(result.error);
