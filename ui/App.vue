<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { nextTick, onMounted, ref } from "vue";
import type { AgentEvent, RunStatus } from "../src/core/loop.js";
import type { Message, TextBlock, ToolUseBlock } from "../src/core/types.js";
import { runTask } from "./agent.js";

type Step = { kind: "step"; id: string; label: string; state: "running" | "ok" | "failed" | "denied"; detail: string };
type Entry = { kind: "user" | "assistant" | "notice"; text: string } | Step;
type Pending = { label: string; content?: string; answer: (ok: boolean) => void };

const files = ref("");
const entries = ref<Entry[]>([]);
const pending = ref<Pending>();
const prompt = ref("");
const busy = ref(false);
const keyInput = ref("");
const hasKey = ref(true);
const promptBox = ref<HTMLInputElement>();
const log = ref<HTMLElement>();
let history: Message[] = [];

const STATE = { running: "等待中", ok: "完成", failed: "没成功", denied: "你没有同意" };
const STOPPED: Record<Exclude<RunStatus, "done">, string> = {
  max_steps: "步数用完了，任务可能没做完。",
  truncated: "回答太长，被截断了。",
  loop: "它一直在重复同样的操作，已自动停止。",
  error: "调用模型出错了。",
};

function describe(name: string, input: any): string {
  switch (name) {
    case "list_dir": return `查看文件夹 ${input.path ?? "."}`;
    case "read_file": return `读取 ${input.path}`;
    case "write_file": return `写入 ${input.path}`;
    case "move_file": return `移动 ${input.from} → ${input.to}`;
    case "delete_file": return `永久删除 ${input.path}`;
    default: return name;
  }
}

async function refreshFiles() {
  files.value = await invoke<string>("list_dir", { path: "." }).catch((e) => `出错了：${e.message ?? e}`);
}

async function add(entry: Entry) {
  entries.value.push(entry);
  await scrollDown();
}

async function scrollDown() {
  await nextTick();
  log.value?.scrollTo({ top: log.value.scrollHeight });
}

function onEvent(e: AgentEvent) {
  if (e.type === "assistant") {
    for (const b of e.content) {
      if (b.type === "text" && (b as TextBlock).text.trim()) add({ kind: "assistant", text: (b as TextBlock).text.trim() });
      if (b.type === "tool_use") {
        const c = b as ToolUseBlock;
        add({ kind: "step", id: c.id, label: describe(c.name, c.input), state: "running", detail: "" });
      }
    }
    return;
  }
  const step = entries.value.find((x): x is Step => x.kind === "step" && x.id === e.result.tool_use_id);
  if (!step) return;
  step.state = !e.result.is_error ? "ok" : e.result.content.includes('"code":"DENIED"') ? "denied" : "failed";
  step.detail = e.result.content;
}

function approve({ name, input }: { name: string; input: any }): Promise<boolean> {
  return new Promise((resolve) => {
    pending.value = {
      label: name === "write_file" ? `覆盖 ${input.path}` : describe(name, input),
      content: name === "write_file" ? input.content : undefined,
      answer: (ok) => {
        pending.value = undefined;
        resolve(ok);
      },
    };
    scrollDown();
  });
}

async function send() {
  const task = prompt.value.trim();
  if (!task || busy.value) return;
  prompt.value = "";
  busy.value = true;
  await add({ kind: "user", text: task });
  const r = await runTask(task, history, approve, onEvent);
  if (r.status === "done" || r.status === "truncated") {
    history = r.messages;
  }
  if (r.status !== "done") {
    // An aborted turn can end mid tool call, which the API would reject next time, so it isn't kept.
    const forgot = r.status === "truncated" ? "" : "这一轮它不会记住，可以重新说一遍。";
    await add({ kind: "notice", text: [STOPPED[r.status], r.error, forgot].filter(Boolean).join("\n") });
  }
  busy.value = false;
  await refreshFiles();
  promptBox.value?.focus();
}

async function saveKey() {
  await invoke("set_key", { key: keyInput.value });
  keyInput.value = "";
  hasKey.value = await invoke<boolean>("has_key");
  await nextTick();
  promptBox.value?.focus();
}

onMounted(async () => {
  hasKey.value = await invoke<boolean>("has_key");
  await refreshFiles();
});
</script>

<template>
  <main>
    <header>
      <h1>deskmate</h1>
      <button v-if="hasKey" type="button" :disabled="busy" @click="hasKey = false">更换 key</button>
    </header>

    <details open>
      <summary>工作文件夹 ~/.deskmate/workspace</summary>
      <pre class="files">{{ files }}</pre>
    </details>

    <section ref="log" class="log" aria-live="polite">
      <p v-if="!entries.length" class="muted">
        {{ hasKey ? "告诉我要做什么，比如：把这些文件按类型整理好" : "先在下面粘贴 MiniMax key，才能开始。" }}
      </p>
      <template v-for="(e, i) in entries" :key="i">
        <details v-if="e.kind === 'step'" class="step" :class="e.state">
          <summary>{{ e.label }} · {{ STATE[e.state] }}</summary>
          <pre>{{ e.detail }}</pre>
        </details>
        <div v-else :class="e.kind">{{ e.text }}</div>
      </template>

      <div v-if="pending" class="approval" role="alertdialog" aria-label="需要你同意">
        <strong>允许{{ pending.label }}吗？</strong>
        <details v-if="pending.content !== undefined">
          <summary>查看新内容</summary>
          <pre>{{ pending.content }}</pre>
        </details>
        <div class="actions">
          <button type="button" class="primary" @click="pending.answer(true)">允许</button>
          <button type="button" @click="pending.answer(false)">拒绝</button>
        </div>
      </div>
      <p v-else-if="busy" class="muted">正在处理…</p>
    </section>

    <form v-if="!hasKey" @submit.prevent="saveKey">
      <input v-model="keyInput" type="password" autocomplete="off" placeholder="粘贴 MiniMax key，按回车（关闭应用后需要重新输入）" />
      <button class="primary" :disabled="!keyInput.trim()">确定</button>
    </form>
    <form v-else @submit.prevent="send">
      <input ref="promptBox" v-model="prompt" placeholder="要我做什么？按回车发送" />
      <button class="primary" :disabled="busy || !prompt.trim()">发送</button>
    </form>
  </main>
</template>

<style>
:root {
  color-scheme: light dark;
  font: 15px/1.6 system-ui, sans-serif;
  --line: #8885;
  --soft: #8882;
  --accent: #2f6f5e;
  --bad: #c0392b;
}
@media (prefers-color-scheme: dark) { :root { --bad: #ff8a7a; } }
* { box-sizing: border-box; }
body { margin: 0; }
main { height: 100vh; max-width: 760px; margin: 0 auto; padding: 12px 16px; display: flex; flex-direction: column; gap: 10px; }
header { display: flex; justify-content: space-between; align-items: center; }
h1 { font-size: 1.2rem; margin: 0; }
pre { margin: 6px 0 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 0.85rem; max-height: 220px; overflow: auto; }
.files { max-height: 110px; }
summary { cursor: pointer; }
.log { flex: 1; min-height: 0; overflow: auto; border-block: 1px solid var(--line); padding: 10px 0; display: flex; flex-direction: column; gap: 8px; }
.log > * { flex-shrink: 0; margin: 0; }
.user, .assistant, .notice { white-space: pre-wrap; overflow-wrap: anywhere; }
.user { align-self: flex-end; max-width: 85%; background: var(--soft); border-radius: 10px; padding: 6px 12px; }
.notice, .failed summary { color: var(--bad); }
.step { font-size: 0.9rem; opacity: 0.85; }
.muted { opacity: 0.65; }
.approval { border: 1px solid var(--accent); border-radius: 10px; padding: 12px; }
.actions { display: flex; gap: 8px; margin-top: 10px; }
form { display: flex; gap: 8px; }
input { flex: 1; min-width: 0; font: inherit; padding: 8px 10px; }
button { font: inherit; padding: 6px 14px; border: 1px solid var(--line); border-radius: 6px; background: var(--soft); color: inherit; }
button.primary { background: var(--accent); border-color: var(--accent); color: #fff; }
button:disabled { opacity: 0.45; }
</style>
