<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, nextTick, onMounted, ref } from "vue";
import type { AgentEvent, ApprovalRequest, RunStatus } from "../src/core/loop.js";
import type { Message, TextBlock, ToolUseBlock } from "../src/core/types.js";
import { runTask, type Folder } from "./agent.js";
import { hasPastedKey, hideKeys, isKeyTalk } from "./key-talk.js";

type State = "waiting" | "ok" | "failed" | "denied";
type Step = { kind: "step"; id: string; name: string; label: string; state: State; detail: string };
type Undo = { kind: "undo"; count: number; done: boolean };
type Entry = { kind: "user" | "assistant" | "notice"; text: string } | Step | Undo;
type Ask = { id: string; verb: string; file: string; what: string; content?: string; checked: boolean };

const files = ref("");
const folders = ref<Folder[]>([]);
const foldersOpen = ref(false);
const folderNames = computed(() => ["工作文件夹", ...folders.value.slice(1).map((f) => f.name + (f.writable ? "" : "（只读）"))].join("、"));
const entries = ref<Entry[]>([]);
const asks = ref<Ask[]>([]);
let answer: (ok: boolean) => void = () => {};
const prompt = ref("");
const busy = ref(false);
const keyInput = ref("");
const hasKey = ref(true);
const editingKey = ref(false);
const keyBox = ref<HTMLInputElement>();
const promptBox = ref<HTMLInputElement>();
const log = ref<HTMLElement>();
let history: Message[] = [];
let moved = 0; // successful moves in the current turn
let undoNote = ""; // tells the model about an undo with the next message
// A message the user cancelled the key form for: it was meant as an ordinary one.
let notKeyTalk = "";

const STATE: Record<State, { icon: string; text: string }> = {
  waiting: { icon: "·", text: "" },
  ok: { icon: "✓", text: "" },
  failed: { icon: "!", text: "没成功" },
  denied: { icon: "–", text: "按你的意思跳过了" },
};
const STOPPED: Record<Exclude<RunStatus, "done">, string> = {
  max_steps: "步数用完了，任务可能没做完。",
  truncated: "回答太长，被截断了。",
  loop: "它一直在重复同样的操作，已自动停止。",
  error: "调用模型出错了。",
};

const base = (p: string) => p.split("/").pop() || p;
const dir = (p: string) => p.split("/").slice(0, -1).join("/");
const place = (d: string) => (d && d !== "." ? `「${d}」` : "工作文件夹");

// Full paths are long; show them from the shared folder's name on.
function short(p: string): string {
  const f = folders.value.find((f) => p === f.path || p.startsWith(`${f.path}/`));
  if (!f) return p;
  return f === folders.value[0] ? p.slice(f.path.length + 1) || "." : f.name + p.slice(f.path.length);
}

// Models sometimes leave out arguments, so nothing here may assume they are present.
function moveText(from: string, to: string): string {
  if (dir(from) === dir(to)) return `改名为 ${base(to)}`;
  return `移到${place(dir(to))}` + (base(from) === base(to) ? "" : `，并改名为 ${base(to)}`);
}

function describe(name: string, input: any): string {
  const path = short(String(input?.path ?? "."));
  const from = short(String(input?.from)), to = short(String(input?.to));
  switch (name) {
    case "list_dir": return path === "." ? "看看工作文件夹" : `看看文件夹 ${path}`;
    case "read_file": return `读 ${path}`;
    case "write_file": return `写 ${path}`;
    case "move_file": return `${base(from)} ${moveText(from, to)}`;
    case "delete_file": return `删除 ${path}`;
    default: return name;
  }
}

function toAsk({ id, name, input }: ApprovalRequest): Ask {
  const i = input as any;
  const common = { id, checked: true, file: short(String(i?.path)) };
  if (name === "write_file") return { ...common, verb: "替换", what: "换成新内容，原内容会丢失", content: String(i?.content) };
  return { ...common, verb: "删除", what: "永久删除，无法恢复" };
}

// "替换 1 个、删除 2 个", from the rows still ticked.
const chosen = computed(() => {
  const counts = new Map<string, number>();
  for (const a of asks.value) if (a.checked) counts.set(a.verb, (counts.get(a.verb) ?? 0) + 1);
  return [...counts].map(([verb, n]) => `${verb} ${n} 个`).join("、");
});

// Moves are undone newest first, so only the latest batch offers the button.
const undoable = computed(() => entries.value.filter((e): e is Undo => e.kind === "undo" && !e.done).at(-1));

// While the card is open it already lists these steps.
const shown = computed(() => entries.value.filter((e) => !(e.kind === "step" && asks.value.some((a) => a.id === e.id))));

function detailOf(name: string, result: { content: string; is_error?: boolean }): string {
  if (result.is_error) return JSON.parse(result.content).error.message;
  return name === "list_dir" || name === "read_file" ? result.content : "";
}

async function refreshFiles() {
  folders.value = await invoke<Folder[]>("list_folders");
  files.value = await invoke<string>("list_dir", { path: "." }).catch((e) => `出错了：${e.message ?? e}`);
}

async function changeFolders(cmd: string, args?: Record<string, unknown>) {
  await invoke(cmd, args).catch((e) => add({ kind: "notice", text: String(e) }));
  await refreshFiles();
}

async function add(entry: Entry) {
  entries.value.push(entry);
  await scrollDown();
}

async function scrollDown() {
  await nextTick();
  log.value?.scrollTo({ top: log.value.scrollHeight });
}

async function undo(entry: Undo) {
  entry.done = true;
  const failed = await invoke<string[]>("undo_moves", { count: entry.count });
  undoNote = "[deskmate] The user undid the most recent moves you made; look at the folders again before relying on file locations.\n\n";
  const back = entry.count - failed.length;
  await add({ kind: "assistant", text: back ? `已撤销，${back} 个已放回原处。` : "没能还原。" });
  if (failed.length) await add({ kind: "notice", text: `这些没能放回去，可能已被改动，或原来的位置有了同名文件：\n${failed.join("\n")}` });
  await refreshFiles();
}

function onEvent(e: AgentEvent) {
  if (e.type === "assistant") {
    for (const b of e.content) {
      if (b.type === "text" && (b as TextBlock).text.trim()) add({ kind: "assistant", text: (b as TextBlock).text.trim() });
      if (b.type === "tool_use") {
        const c = b as ToolUseBlock;
        add({ kind: "step", id: c.id, name: c.name, label: describe(c.name, c.input), state: "waiting", detail: "" });
      }
    }
    return;
  }
  if (e.name === "move_file" && !e.result.is_error) moved++;
  const step = entries.value.find((x): x is Step => x.kind === "step" && x.id === e.result.tool_use_id);
  if (!step) return;
  step.state = !e.result.is_error ? "ok" : e.result.content.includes('"code":"DENIED"') ? "denied" : "failed";
  step.detail = step.state === "denied" ? "" : detailOf(e.name, e.result);
}

function approve(calls: ApprovalRequest[]): Promise<boolean[]> {
  asks.value = calls.map(toAsk);
  scrollDown();
  return new Promise((resolve) => {
    answer = (ok) => {
      const answers = asks.value.map((a) => ok && a.checked);
      asks.value = [];
      resolve(answers);
    };
  });
}

async function send() {
  const task = prompt.value.trim();
  if (!task || busy.value) return;
  if (hasPastedKey(task) || (isKeyTalk(task) && task !== notKeyTalk)) {
    await add({ kind: "user", text: hideKeys(task) });
    return editKey("好，在下面粘贴新的 key 就行。");
  }
  prompt.value = "";
  busy.value = true;
  await add({ kind: "user", text: task });
  moved = 0;
  const r = await runTask(undoNote + task, folders.value, history, approve, onEvent);
  if (r.status === "done" || r.status === "truncated") {
    history = r.messages;
    undoNote = "";
  }
  if (r.status !== "done") {
    // An aborted turn can end mid tool call, which the API would reject next time, so it isn't kept.
    const forgot = r.status === "truncated" ? "" : "这一轮它不会记住，可以重新说一遍。";
    if (r.error?.startsWith("401")) await editKey("这个 key 用不了，可能填错了或已失效。请在下面换一个。");
    else await add({ kind: "notice", text: [STOPPED[r.status], r.error, forgot].filter(Boolean).join("\n") });
  }
  if (moved) await add({ kind: "undo", count: moved, done: false });
  busy.value = false;
  await refreshFiles();
  (keyBox.value ?? promptBox.value)?.focus();
}

// The message that led here stays in the prompt box, so cancelling loses nothing.
async function editKey(why: string) {
  editingKey.value = true;
  await add({ kind: "assistant", text: why });
  keyBox.value?.focus();
}

function cancelKey() {
  notKeyTalk = prompt.value.trim();
  return closeKey();
}

async function closeKey() {
  editingKey.value = false;
  await nextTick();
  promptBox.value?.focus();
}

async function saveKey() {
  await invoke("set_key", { key: keyInput.value });
  keyInput.value = "";
  hasKey.value = await invoke<boolean>("has_key");
  if (isKeyTalk(prompt.value)) prompt.value = "";
  await add({ kind: "assistant", text: "key 设置好了。" });
  await closeKey();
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
    </header>

    <section ref="log" class="log" aria-live="polite">
      <p v-if="!entries.length" class="muted">
        {{ hasKey ? "告诉我要做什么，比如：把这些文件按类型整理好" : "先在下面粘贴 MiniMax key，才能开始。" }}
      </p>
      <template v-for="(e, i) in shown" :key="i">
        <component :is="e.detail ? 'details' : 'div'" v-if="e.kind === 'step'" class="step" :class="e.state">
          <component :is="e.detail ? 'summary' : 'div'" class="line">
            <span class="icon" aria-hidden="true">{{ STATE[e.state].icon }}</span>
            <span>{{ e.label }}<template v-if="STATE[e.state].text">，{{ STATE[e.state].text }}</template></span>
          </component>
          <pre v-if="e.detail">{{ e.detail }}</pre>
        </component>
        <button v-else-if="e.kind === 'undo'" v-show="e === undoable" type="button" class="undo" :disabled="busy" @click="undo(e)">
          撤销这 {{ e.count }} 次移动
        </button>
        <div v-else-if="e.kind === 'user'" class="user-row"><div class="user">{{ e.text }}</div></div>
        <div v-else :class="e.kind">{{ e.text }}</div>
      </template>

      <Transition name="rise">
        <div v-if="asks.length" class="ask" role="group" aria-labelledby="ask-title">
          <p id="ask-title" class="ask-title">我打算这样做，可以吗？</p>
          <ul>
            <li v-for="a in asks" :key="a.id">
              <label>
                <input v-model="a.checked" type="checkbox" />
                <span class="ask-text">
                  <span class="file">{{ a.file }}</span>
                  <span class="what">{{ a.what }}</span>
                </span>
              </label>
              <details v-if="a.content !== undefined">
                <summary>看看新内容</summary>
                <pre>{{ a.content }}</pre>
              </details>
            </li>
          </ul>
          <div class="actions">
            <button type="button" class="primary" :disabled="!chosen" @click="answer(true)">{{ chosen ? `好，${chosen}` : "没有选中的" }}</button>
            <button type="button" class="quiet" @click="answer(false)">都先不要</button>
          </div>
        </div>
      </Transition>
      <p v-if="busy && !asks.length" class="muted thinking">正在处理…</p>
    </section>

    <form v-if="!hasKey || editingKey" @submit.prevent="saveKey">
      <input ref="keyBox" v-model="keyInput" type="password" autocomplete="off" placeholder="粘贴 MiniMax key，按回车（关闭应用后需要重新输入）" />
      <button class="primary" :disabled="!keyInput.trim()">确定</button>
      <button v-if="hasKey" type="button" class="quiet" @click="cancelKey">取消</button>
    </form>
    <form v-else @submit.prevent="send">
      <input ref="promptBox" v-model="prompt" placeholder="要我做什么？按回车发送" />
      <button class="primary" :disabled="busy || !prompt.trim()">发送</button>
    </form>

    <footer>
      <div v-if="foldersOpen" id="folders" class="folders">
        <div class="folder"><span class="folder-name">工作文件夹 <span class="muted">~/.deskmate/workspace，可修改</span></span></div>
        <pre class="files">{{ files }}</pre>
        <div v-for="f in folders.slice(1)" :key="f.path" class="folder">
          <span class="folder-name" :title="f.path">{{ f.name }} <span class="muted">{{ f.writable ? "可修改" : "只读" }}</span></span>
          <button type="button" class="quiet small" :disabled="busy" @click="changeFolders('set_folder_writable', { path: f.path, writable: !f.writable })">
            {{ f.writable ? "改回只读" : "允许修改" }}
          </button>
          <button type="button" class="quiet small" :disabled="busy" :aria-label="`移除 ${f.name}`" @click="changeFolders('remove_folder', { path: f.path })">移除</button>
        </div>
      </div>
      <div class="footline">
        <button type="button" class="quiet tiny summary" :aria-expanded="foldersOpen" aria-controls="folders" @click="foldersOpen = !foldersOpen">
          {{ foldersOpen ? "▾" : "▸" }} 能看到：{{ folderNames }}
        </button>
        <button type="button" class="quiet tiny" :disabled="busy" title="deskmate 读到的内容会发给 MiniMax 处理" @click="changeFolders('add_folder')">＋ 添加文件夹</button>
      </div>
    </footer>
  </main>
</template>

<style>
/* One brand green plus neutrals tinted toward it. Components use the role tokens only. */
:root {
  color-scheme: light dark;
  font: 15px/1.6 system-ui, sans-serif;
  --green-50: #edf5f2;
  --green-300: #8cc4b3;
  --green-400: #6db09c;
  --green-600: #2f6f5e;
  --green-700: #265b4d;
  --green-800: #1d483d;
  --grey-0: #ffffff;
  --grey-50: #f5f8f7;
  --grey-100: #e9eeec;
  --grey-200: #d9e0dd;
  --grey-500: #5d6b66;
  --grey-900: #1b2320;

  --color-bg: var(--grey-0);
  --color-surface: var(--grey-50);
  --color-hover: var(--grey-100);
  --color-border: var(--grey-200);
  --color-text: var(--grey-900);
  --color-text-secondary: var(--grey-500);
  --color-primary: var(--green-600);
  --color-primary-hover: var(--green-700);
  --color-primary-pressed: var(--green-800);
  --color-on-primary: var(--grey-0);
  --color-error: #b3372a;
  --shadow: 0 1px 2px rgb(27 60 50 / 0.06), 0 8px 24px rgb(27 60 50 / 0.1);
}
@media (prefers-color-scheme: dark) {
  :root {
    --color-bg: #191e1c;
    --color-surface: #232a27;
    --color-hover: #2d3531;
    --color-border: #36403c;
    --color-text: #e6ebe9;
    --color-text-secondary: #9daaa5;
    --color-primary: var(--green-400);
    --color-primary-hover: var(--green-300);
    --color-primary-pressed: var(--green-300);
    --color-on-primary: #10201b;
    --color-error: #f0948a;
    --shadow: 0 8px 24px rgb(8 18 14 / 0.4);
  }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--color-bg); color: var(--color-text); }
main { height: 100vh; max-width: 760px; margin: 0 auto; padding: 14px 18px 8px; display: flex; flex-direction: column; gap: 10px; }
h1 { font-size: 1.1rem; margin: 0; }
pre { margin: 6px 0 0; white-space: pre-wrap; overflow-wrap: anywhere; font: 0.85rem/1.6 ui-monospace, monospace; max-height: 220px; overflow: auto; }
.files { margin: 0 0 4px 12px; max-height: 110px; }
.folders { max-height: 34vh; overflow: auto; font-size: 0.87rem; padding: 4px 6px 8px; }
.footline { display: flex; justify-content: space-between; gap: 8px; }
.folder { display: flex; align-items: center; gap: 2px; }
.folder-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
summary { cursor: pointer; }
.muted { color: var(--color-text-secondary); }

.log { flex: 1; min-height: 0; overflow: auto; margin: 0 -18px; padding: 12px 18px 20px; display: flex; flex-direction: column; gap: 10px; }
.log > * { flex-shrink: 0; margin: 0; }
.user, .assistant, .notice { white-space: pre-wrap; overflow-wrap: anywhere; }
/* The latest question stays in view while its answer scrolls below it. */
.user-row { position: sticky; top: -12px; z-index: 1; display: flex; justify-content: flex-end; padding: 8px 0; background: var(--color-bg); }
.user { max-width: 85%; max-height: 25vh; overflow: auto; background: var(--color-hover); border-radius: 16px 16px 4px 16px; padding: 8px 14px; }
.notice { color: var(--color-error); }

.step { font-size: 0.9rem; color: var(--color-text-secondary); }
.step .line { display: flex; gap: 8px; list-style: none; }
.step .line::-webkit-details-marker { display: none; }
.step summary.line:hover { color: var(--color-text); }
.step pre { margin-left: 22px; }
.icon { width: 14px; text-align: center; flex: none; }
.failed .icon { color: var(--color-error); font-weight: 700; }

.ask { background: var(--color-surface); border-radius: 18px; box-shadow: var(--shadow); padding: 18px; }
.ask-title { margin: 0 0 8px; font-weight: 600; }
.ask ul { list-style: none; margin: 0 -8px; padding: 0; max-height: 40vh; overflow: auto; }
.ask label { display: flex; align-items: flex-start; gap: 12px; padding: 8px; border-radius: 10px; cursor: pointer; }
.ask label:hover { background: var(--color-hover); }
.ask input[type="checkbox"] { flex: none; width: 17px; height: 17px; margin: 4px 0 0; accent-color: var(--color-primary); }
.ask-text { flex: 1; min-width: 0; display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; gap: 0 16px; overflow-wrap: anywhere; }
.what { font-size: 0.87rem; color: var(--color-error); }
.ask li details { margin: 0 8px 8px 37px; font-size: 0.87rem; }
label:has(input:not(:checked)) .ask-text { opacity: 0.55; }
label:has(input:not(:checked)) .file { text-decoration: line-through; }
.actions { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 12px; }

.rise-enter-active { transition: opacity 0.22s ease-out, transform 0.22s ease-out; }
.rise-enter-from { opacity: 0; transform: translateY(10px); }
@media (prefers-reduced-motion: reduce) { .rise-enter-active { transition: none; } }

form { display: flex; gap: 8px; }
form input { flex: 1; min-width: 0; font: inherit; color: inherit; background: var(--color-surface); border: 1px solid var(--color-border); border-radius: 12px; padding: 9px 14px; }
button { font: inherit; padding: 8px 16px; border: 0; border-radius: 12px; cursor: pointer; transition: background 0.15s; }
button.primary { background: var(--color-primary); color: var(--color-on-primary); }
button.primary:hover { background: var(--color-primary-hover); }
button.primary:active { background: var(--color-primary-pressed); }
button.quiet { background: transparent; color: var(--color-text-secondary); }
button.quiet:hover { background: var(--color-hover); color: var(--color-text); }
button.small { font-size: 0.87rem; padding: 4px 10px; }
button.tiny { font-size: 0.8rem; padding: 2px 6px; flex: none; }
button.summary { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
button.undo { align-self: flex-start; background: var(--color-surface); color: var(--color-primary); }
button.undo:hover { background: var(--color-hover); }
button:disabled { opacity: 0.5; cursor: default; pointer-events: none; }
:focus-visible { outline: 2px solid var(--color-primary); outline-offset: 2px; }
</style>
