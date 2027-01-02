<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { computed, nextTick, onMounted, ref } from "vue";
import type { ApprovalRequest, Mode, RunResult, RunStatus } from "../src/core/loop.js";
import { repairHistory } from "../src/core/history.js";
import type { Message } from "../src/core/types.js";
import { runTask } from "./agent.js";
import { foldersNote, GO_NOTE, UNDO_NOTE, undoNote, type Folder } from "./notes.js";
import { hasPastedKey, hideKeys, isKeyTalk } from "./key-talk.js";
import { deleteChat, listChats, readChat, saveRecord, type ChatInfo, type ChatRecord } from "./chats.js";
import Markdown from "./Markdown.vue";
import Sidebar from "./Sidebar.vue";
import { explain, outcome, type Offer, type Undone } from "./undo-talk.js";
import { short, show, type Entry, type State, type Undo } from "./transcript.js";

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
let promptFolders: Folder[] = []; // what this chat's system prompt says; fixed once it starts
let knownFolders: Folder[] = []; // what the model was last told
let stopper: AbortController | undefined;
const stopping = ref(false);
const inbox = ref<string[]>([]); // sent while it works, not yet seen by the model
const planFirst = ref(false); // the 先出计划 switch
const planReady = ref(false); // the last answer is a plan the user can start
let undoNotes = ""; // what undos did, until the next message carries it
const chats = ref<ChatInfo[]>([]);
const chatId = ref(""); // empty until the first message creates the file
const chatFolder = ref<Pick<Folder, "path" | "name">>({ path: "", name: "" });
const sidebarOpen = ref(window.innerWidth >= 760);
// A message the user cancelled the key form for: it was meant as an ordinary one.
let notKeyTalk = "";

const STATE: Record<State, { icon: string; text: string }> = {
  waiting: { icon: "·", text: "" },
  ok: { icon: "✓", text: "" },
  failed: { icon: "!", text: "没成功" },
  denied: { icon: "–", text: "按你的意思跳过了" },
  stopped: { icon: "–", text: "停止了，没有做" },
  planned: { icon: "–", text: "先不做，只写进计划" },
  changed: { icon: "!", text: "没有动：这个文件在动手前变了。要继续的话，需要你重新确认" },
  interrupted: { icon: "–", text: "先没做，等它看完你的新消息" },
};
const STOPPED: Record<Exclude<RunStatus, "done" | "stopped">, string> = {
  max_steps: "步数用完了，任务可能没做完。",
  truncated: "回答太长，被截断了。",
  loop: "它一直在重复同样的操作，已自动停止。",
  error: "调用模型出错了。",
  bad_reply: "模型这次返回的内容不完整，没法接着做。做完的步骤会保留，可以说“继续”再试一次。",
};

function toAsk({ id, name, input }: ApprovalRequest): Ask {
  const i = input as any;
  const common = { id, checked: true, file: short(String(i?.path), folders.value) };
  if (name === "write_file") return { ...common, verb: "替换", what: "换成新内容，原来的放进废纸篓", content: String(i?.content) };
  return { ...common, verb: "删除", what: "移到废纸篓" };
}

// "替换 1 个、删除 2 个", from the rows still ticked.
const chosen = computed(() => {
  const counts = new Map<string, number>();
  for (const a of asks.value) if (a.checked) counts.set(a.verb, (counts.get(a.verb) ?? 0) + 1);
  return [...counts].map(([verb, n]) => `${verb} ${n} 个`).join("、");
});

// Changes are undone newest first, so only the latest batch offers the button. What an undo
// could not restore can always be tried again.
const undoable = computed(() => entries.value.filter((e): e is Undo => e.kind === "undo" && !e.done && !e.retry).at(-1));

// While the card is open it already lists these steps.
const shown = computed(() => entries.value.filter((e) => !(e.kind === "step" && asks.value.some((a) => a.id === e.id))));

async function refreshFiles() {
  folders.value = await invoke<Folder[]>("list_folders");
  if (!chatFolder.value.path) chatFolder.value = folders.value[0];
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
  const undone = await invoke<Undone>("undo_task", { task: entry.task }).catch(async (e) => {
    entry.done = false;
    await add({ kind: "notice", text: `撤销没有完成，可以再试一次：${e}` });
  });
  if (!undone) return;
  const { failed, unsure } = undone;
  const text = outcome(undone), note = undoNote(undone, folders.value[0].path);
  if (entry.count) {
    await add({ kind: "assistant", text });
    if (entry.chat === chatId.value) {
      tellUndo(note);
      await save({ type: "undo", text, note });
    } else if (chats.value.some((c) => c.id === entry.chat)) {
      // Offered on the start screen: the chat it belongs to learns of it when it is opened.
      await saveRecord(entry.chat, { type: "undo", text, note }).catch(() => {});
    }
    if (unsure.length) await add({ kind: "notice", text: `这些说不准有没有做完，我没有动，请你看一下：\n${unsure.join("\n")}` });
  }
  if (failed.length) {
    await add({ kind: "notice", text: explain(failed, (path) => short(path, folders.value)) });
    await add({ kind: "undo", task: entry.task, chat: entry.chat, count: failed.length, done: false, retry: true });
  }
  await refreshFiles();
}

// Adds up, because trying the rest again doesn't take back what worked before.
function tellUndo(note: string) {
  if (!undoNotes.endsWith(note)) undoNotes += note;
}

async function giveUp(entry: Undo) {
  entry.done = true;
  await invoke("give_up_undo", { task: entry.task });
}

// After a restart, or when its chat is opened again, the last task can still be undone, and so
// can whatever an earlier undo could not restore.
async function offerUndo(chat?: string) {
  for (const o of await invoke<Offer[]>("undo_offers")) {
    if (chat && o.chat !== chat) continue;
    if (o.unsure.length) {
      await add({ kind: "notice", text: `上次没做完就停了。这些文件说不准有没有改好，我没有动，请你看一下：\n${o.unsure.join("\n")}` });
    }
    if (o.failed.length) await add({ kind: "notice", text: `之前撤销时，这些还没能还原：\n${o.failed.join("\n")}` });
    await add({ kind: "undo", task: o.task, chat: o.chat, count: o.count, done: false, earlier: true, retry: o.failed.length > 0 });
  }
}

let saveFailed = false;
async function save(record: ChatRecord) {
  await saveRecord(chatId.value, record).catch(async (e) => {
    if (!saveFailed) await add({ kind: "notice", text: `聊天记录没能保存：${e}` });
    saveFailed = true;
  });
}

function newChat(folder = folders.value[0]) {
  if (busy.value) return;
  chatId.value = "";
  chatFolder.value = { path: folder.path, name: folder.name };
  entries.value = [];
  history = [];
  undoNotes = "";
  planFirst.value = planReady.value = false;
  if (window.innerWidth < 760) sidebarOpen.value = false;
  promptBox.value?.focus();
}

async function openChat(chat: ChatInfo) {
  if (busy.value || chat.id === chatId.value) return;
  const records = await readChat(chat.id).catch((e) => void add({ kind: "notice", text: `打不开这个对话：${e}` }));
  // The user may have sent a message while it was loading: stay in the chat that is working.
  if (!records || busy.value) return;
  newChat(chat.meta.folder as Folder);
  chatId.value = chat.id;
  promptFolders = knownFolders = chat.meta.folders ?? folders.value;
  const messages: Message[] = [];
  const restored: Entry[] = [];
  for (const r of records) {
    if (r.type === "message") {
      const m = { role: r.role, content: r.content };
      messages.push(m);
      if (typeof m.content === "string") undoNotes = "";
      show(restored, m, folders.value);
    } else if (r.type === "folders") {
      knownFolders = r.folders;
    } else if (r.type === "undo") {
      tellUndo(r.note ?? (r.text === "没能还原。" ? undoNote({ restored: 0, back: [], failed: [], unsure: [] }, "") : UNDO_NOTE));
      restored.push({ kind: "assistant", text: r.text });
    }
  }
  for (const e of restored) if (e.kind === "step" && e.state === "waiting") e.state = "failed";
  entries.value = restored;
  history = repairHistory(messages);
  await offerUndo(chat.id);
  await scrollDown();
}

async function removeChat(chat: ChatInfo) {
  await deleteChat(chat.id).catch((e) => add({ kind: "notice", text: `没能删除：${e}` }));
  if (chat.id === chatId.value) newChat();
  chats.value = await listChats();
}

function approve(calls: ApprovalRequest[]): Promise<boolean[]> {
  // The user just said something or pressed stop: the loop holds these steps back, so there is nothing to ask.
  if (inbox.value.length || stopping.value) return Promise.resolve(calls.map(() => false));
  asks.value = calls.map(toAsk);
  scrollDown();
  return new Promise((resolve) => {
    answer = (ok) => {
      answer = () => {};
      const answers = asks.value.map((a) => ok && a.checked);
      asks.value = [];
      resolve(answers);
    };
  });
}

async function send() {
  const task = prompt.value.trim();
  if (!task || stopping.value) return;
  if (busy.value) return interject(task);
  if (hasPastedKey(task) || (isKeyTalk(task) && task !== notKeyTalk)) {
    await add({ kind: "user", text: hideKeys(task) });
    return editKey("好，在下面粘贴新的 key 就行。");
  }
  prompt.value = "";
  promptBox.value?.focus(); // so the user can keep typing while it works
  await run(task, planFirst.value ? "plan" : "craft");
}

async function interject(text: string) {
  if (hasPastedKey(text) || isKeyTalk(text)) {
    return add({ kind: "notice", text: "这句没有发出去。要换 key，等它做完或先按停止。" });
  }
  prompt.value = "";
  inbox.value.push(text);
  answer(false); // an open approval card is out of date now; the loop holds those steps back
  await scrollDown();
}

async function startPlan() {
  planFirst.value = false;
  await run("就按这个计划做。", "craft", GO_NOTE);
}

async function run(task: string, mode: Mode, note = "") {
  busy.value = true;
  stopper = new AbortController(); // before the first await, so the stop button works from the start
  planReady.value = false;
  let changed = 0, taskId = 0;
  const said: Message[] = []; // kept here, so that nothing is forgotten if the run breaks off
  let r: RunResult | undefined, broke: any;
  try {
    if (!chatId.value) {
      chatId.value = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
      promptFolders = knownFolders = folders.value;
      await save({ type: "meta", title: task.split("\n")[0].slice(0, 40), folder: chatFolder.value, folders: folders.value });
      chats.value = await listChats();
    }
    // Before the notes are used up: if this fails, the next message still needs them.
    taskId = await invoke<number>("begin_task", { chat: chatId.value });
    let text = undoNotes + note + task;
    undoNotes = "";
    if (JSON.stringify(knownFolders) !== JSON.stringify(folders.value)) {
      knownFolders = folders.value;
      text = foldersNote(folders.value) + text;
      await save({ type: "folders", folders: folders.value });
    }
    r = await runTask({
      task: text,
      history,
      promptFolders,
      about: chatFolder.value.path,
      approve,
      mode,
      signal: stopper.signal,
      inbox: inbox.value,
      onMessage(m) {
        said.push(m);
        void save({ type: "message", ...m });
        changed += show(entries.value, m, folders.value);
        void scrollDown();
      },
    });
  } catch (e) {
    broke = e;
  }
  const sent = said.length > 0;
  try {
    stopping.value = false;
    if (sent) history = repairHistory([...history, ...said]);
    if (!r) {
      const what = sent ? "程序出错了，没能做完。做完的步骤会保留，可以再试一次。" : "程序出错了，还没开始做。可以再试一次。";
      await add({ kind: "notice", text: `${what}\n${broke?.message ?? broke}` });
    } else if (r.status === "stopped") await add({ kind: "assistant", text: "已停止，做完的部分会保留。" });
    else if (r.status !== "done") {
      if (r.error?.startsWith("401")) await editKey("这个 key 用不了，可能填错了或已失效。请在下面换一个。");
      else await add({ kind: "notice", text: [STOPPED[r.status], r.error].filter(Boolean).join("\n") });
    }
    if (changed) await add({ kind: "undo", task: taskId, chat: chatId.value, count: changed, done: false });
    // A plan that could not be started is still there to start.
    planReady.value = sent ? mode === "plan" && r?.status === "done" : note === GO_NOTE;
    if (planReady.value) await scrollDown();
  } finally {
    // Whatever the model never got to see goes back into the box, but not the words of the plan button.
    prompt.value = [sent || note ? "" : task, ...inbox.value.splice(0), prompt.value].filter(Boolean).join(" ");
    busy.value = false;
  }
  chats.value = await listChats();
  await refreshFiles();
  (keyBox.value ?? promptBox.value)?.focus();
}

function stop() {
  stopping.value = true;
  stopper?.abort();
  answer(false); // closes the approval card if it is open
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
  const text = await invoke<boolean>("set_key", { key: keyInput.value }).then(
    (kept) => (kept ? "key 设置好了，以后打开不用再填。" : "key 设置好了。这是开发版，关闭后不会记住。"),
    (e) => `key 这次可以用，但没能存进系统，下次打开要重新填：${e}`,
  );
  keyInput.value = "";
  hasKey.value = await invoke<boolean>("has_key");
  if (isKeyTalk(prompt.value)) prompt.value = "";
  await add({ kind: "assistant", text });
  await closeKey();
}

onMounted(async () => {
  hasKey.value = await invoke<boolean>("has_key");
  await refreshFiles();
  chats.value = await listChats();
  await offerUndo();
});
</script>

<template>
  <div class="app">
  <Sidebar v-if="sidebarOpen" :chats="chats" :folders="folders" :current="chatId" :busy="busy" @new="newChat" @open="openChat" @remove="removeChat" />
  <main>
    <header>
      <button type="button" class="quiet icon-button" :aria-expanded="sidebarOpen" aria-label="历史对话" title="历史对话" @click="sidebarOpen = !sidebarOpen">☰</button>
      <h1>deskmate</h1>
      <span v-if="chatFolder.path && chatFolder.path !== folders[0]?.path" class="muted">{{ chatFolder.name }}</span>
    </header>

    <section ref="log" class="log" aria-live="polite">
      <p v-if="entries.every((e) => e.kind === 'undo')" class="muted">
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
        <div v-else-if="e.kind === 'undo' && e.retry" v-show="!e.done" class="actions">
          <button type="button" class="undo" :disabled="busy" @click="undo(e)">再试一次，还原这 {{ e.count }} 处</button>
          <button type="button" class="quiet" :disabled="busy" @click="giveUp(e)">不用还原了</button>
        </div>
        <button v-else-if="e.kind === 'undo'" v-show="e === undoable" type="button" class="undo" :disabled="busy" @click="undo(e)">
          {{ !e.count ? "知道了" : e.earlier ? `撤销上次任务的 ${e.count} 处改动` : `撤销这 ${e.count} 处改动` }}
        </button>
        <div v-else-if="e.kind === 'user'" class="user-row"><div class="user">{{ e.text }}</div></div>
        <Markdown v-else-if="e.kind === 'assistant'" :text="e.text" />
        <div v-else :class="e.kind">{{ e.text }}</div>
      </template>

      <div v-if="planReady" class="actions">
        <button type="button" class="primary" @click="startPlan">按计划做</button>
        <span class="muted hint">想调整的话，直接在下面说</span>
      </div>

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
      <div v-for="(text, i) in inbox" :key="`inbox${i}`" class="queued">
        <div class="user">{{ text }}</div>
        <span class="muted hint">做完手上这步就看</span>
      </div>
      <p v-if="busy && !asks.length" class="muted thinking">正在处理…</p>
    </section>

    <form v-if="!hasKey || editingKey" @submit.prevent="saveKey">
      <input ref="keyBox" v-model="keyInput" type="password" autocomplete="off" placeholder="粘贴 MiniMax key，按回车" />
      <button class="primary" :disabled="!keyInput.trim()">确定</button>
      <button v-if="hasKey" type="button" class="quiet" @click="cancelKey">取消</button>
    </form>
    <form v-else @submit.prevent="send">
      <input ref="promptBox" v-model="prompt" :placeholder="busy ? '想补充什么，直接说' : '要我做什么？按回车发送'" />
      <button type="button" class="quiet toggle" :aria-pressed="planFirst" :disabled="busy" title="只看文件，先给你一份计划，你同意后才动手" @click="planFirst = !planFirst">
        {{ planFirst ? "✓ " : "" }}先出计划
      </button>
      <button v-if="!busy || prompt.trim()" class="primary round" :disabled="!prompt.trim() || stopping" aria-label="发送" title="发送">
        <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5.5 11.5 12 5l6.5 6.5" /></svg>
      </button>
      <button v-if="busy" type="button" class="stop round" :disabled="stopping" :aria-label="stopping ? '停止中' : '停止'" :title="stopping ? '停止中…' : '停止'" @click="stop"></button>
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
  </div>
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
.app { display: flex; height: 100vh; }
header { display: flex; align-items: center; gap: 8px; }
main { flex: 1; min-width: 0; height: 100vh; max-width: 760px; margin: 0 auto; padding: 14px 18px 8px; display: flex; flex-direction: column; gap: 10px; }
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
.user, .notice { white-space: pre-wrap; overflow-wrap: anywhere; }
/* The latest question stays in view while its answer scrolls below it. */
.user-row { position: sticky; top: -12px; z-index: 1; display: flex; justify-content: flex-end; padding: 8px 0; background: var(--color-bg); }
.user { max-width: 85%; max-height: 25vh; overflow: auto; background: var(--color-hover); border-radius: 16px 16px 4px 16px; padding: 8px 14px; }
.queued { display: flex; flex-direction: column; align-items: flex-end; }
.notice { color: var(--color-error); }

.step { font-size: 0.9rem; color: var(--color-text-secondary); }
.step .line { display: flex; gap: 8px; list-style: none; }
.step .line::-webkit-details-marker { display: none; }
.step summary.line:hover { color: var(--color-text); }
.step pre { margin-left: 22px; }
.icon { width: 14px; text-align: center; flex: none; }
.failed .icon, .changed .icon { color: var(--color-error); font-weight: 700; }

.ask { background: var(--color-surface); border-radius: 18px; box-shadow: var(--shadow); padding: 18px; }
.ask-title { margin: 0 0 8px; font-weight: 600; }
.ask ul { list-style: none; margin: 0 -8px; padding: 0; max-height: 40vh; overflow: auto; }
.ask label { display: flex; align-items: flex-start; gap: 12px; padding: 8px; border-radius: 10px; cursor: pointer; }
.ask label:hover { background: var(--color-hover); }
.ask input[type="checkbox"] { flex: none; width: 17px; height: 17px; margin: 4px 0 0; accent-color: var(--color-primary); }
.ask-text { flex: 1; min-width: 0; display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; gap: 0 16px; overflow-wrap: anywhere; }
.what { font-size: 0.87rem; color: var(--color-text-secondary); }
.ask li details { margin: 0 8px 8px 37px; font-size: 0.87rem; }
label:has(input:not(:checked)) .ask-text { opacity: 0.55; }
label:has(input:not(:checked)) .file { text-decoration: line-through; }
.actions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin-top: 12px; }

.hint { font-size: 0.87rem; padding-left: 6px; }

.rise-enter-active { transition: opacity 0.22s ease-out, transform 0.22s ease-out; }
.rise-enter-from { opacity: 0; transform: translateY(10px); }
@media (prefers-reduced-motion: reduce) { .rise-enter-active { transition: none; } }

form { display: flex; gap: 8px; }
form input { flex: 1; min-width: 0; font: inherit; color: inherit; background: var(--color-surface); border: 1px solid var(--color-border); border-radius: 12px; padding: 9px 14px; }
form input::placeholder { color: var(--color-text-secondary); opacity: 1; }
button { font: inherit; padding: 8px 16px; border: 0; border-radius: 12px; cursor: pointer; transition: background 0.15s; }
button.primary { background: var(--color-primary); color: var(--color-on-primary); }
button.primary:hover { background: var(--color-primary-hover); }
button.primary:active { background: var(--color-primary-pressed); }
button.round { flex: none; align-self: center; display: grid; place-items: center; width: 38px; height: 38px; padding: 0; border-radius: 50%; }
button.stop { background: var(--color-hover); }
button.stop::after { content: ""; width: 12px; height: 12px; border-radius: 3px; background: var(--color-text-secondary); }
button.stop:hover { background: var(--color-border); }
button.stop:active::after { background: var(--color-text); }
button.quiet { background: transparent; color: var(--color-text-secondary); }
button.quiet:hover { background: var(--color-hover); color: var(--color-text); }
button.toggle { flex: none; }
button.toggle[aria-pressed="true"] { background: var(--color-hover); color: var(--color-primary); }
button.icon-button { padding: 4px 10px; margin-left: -10px; }
button.small { font-size: 0.87rem; padding: 4px 10px; }
button.tiny { font-size: 0.8rem; padding: 2px 6px; flex: none; }
button.summary { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
button.undo { align-self: flex-start; background: var(--color-surface); color: var(--color-primary); }
button.undo:hover { background: var(--color-hover); }
button:disabled { opacity: 0.5; cursor: default; pointer-events: none; }
:focus-visible { outline: 2px solid var(--color-primary); outline-offset: 2px; }
</style>
