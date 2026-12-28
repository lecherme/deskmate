// Runs the script of ui/App.vue without a window: nothing is drawn, and the Rust side is faked.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createRenderer } from "vue";
// @ts-expect-error tsc can't read .vue files here; vue-tsc checks this one
import App from "../ui/App.vue";

const rust = vi.hoisted(() => ({ commands: {} as Record<string, (args: any) => unknown>, calls: [] as { cmd: string; args: any }[] }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args: any) => {
    rust.calls.push({ cmd, args: args && JSON.parse(JSON.stringify(args)) });
    return rust.commands[cmd]?.(args) ?? null;
  },
}));

const called = (cmd: string) => rust.calls.filter((c) => c.cmd === cmd).map((c) => c.args);
const reply = (...content: unknown[]) => ({ content, stop_reason: "end_turn", usage: { input_tokens: 1, output_tokens: 1 } });
const say = (text: string) => ({ type: "text", text });
const use = (name: string, input: unknown) => ({ type: "tool_use", id: "t1", name, input });

// Something the fake Rust side answers only when the test says so.
function held<T>() {
  let release!: (value: T) => void;
  const promise = new Promise<T>((resolve) => (release = resolve));
  return { promise, release };
}

const work = { path: "/w", name: "workspace", writable: true };
const chatB = { id: "B", meta: { type: "meta", title: "b", folder: work, folders: [work] }, updated: 1 };

let unmount = () => {};
async function open(): Promise<any> {
  const none = () => null;
  const { createApp } = createRenderer<any, any>({
    createComment: () => ({}), createText: () => ({}), createElement: () => ({}),
    insert() {}, remove() {}, patchProp() {}, setText() {}, setElementText() {}, parentNode: none, nextSibling: none,
  });
  const app = createApp({ ...App, render: none });
  const vm = app.mount({}) as any;
  unmount = () => app.unmount();
  await vi.waitFor(() => expect(called("undo_offers")).toHaveLength(1));
  return vm.$.setupState;
}

beforeEach(() => {
  vi.stubGlobal("window", { innerWidth: 1000 });
  rust.calls = [];
  let tasks = 0;
  rust.commands = {
    has_key: () => true,
    list_folders: () => [work],
    list_dir: () => "(empty)",
    list_chats: () => [chatB],
    undo_offers: () => [],
    begin_task: () => ++tasks,
    complete: () => reply(say("ok")),
  };
});
afterEach(() => {
  unmount();
  vi.unstubAllGlobals();
});

async function send(ui: any, text: string) {
  ui.prompt = text;
  await ui.send();
}

it("keeps chats apart when a message is sent while another chat is still loading", async () => {
  const ui = await open();
  await send(ui, "first in A");
  const a = ui.chatId;

  const loading = held<unknown[]>();
  const answer = held<unknown>();
  rust.commands.read_chat = () => loading.promise;
  rust.commands.complete = () => answer.promise;
  const opening = ui.openChat(chatB);
  const sending = send(ui, "second in A");
  await vi.waitFor(() => expect(called("complete")).toHaveLength(2));
  loading.release([chatB.meta, { type: "message", role: "user", content: "from B" }, { type: "message", role: "assistant", content: [say("B says")] }]);
  await opening;
  answer.release(reply(say("answer in A")));
  await sending;
  rust.commands.complete = () => reply(say("ok"));
  await send(ui, "third in A");

  expect(ui.chatId).toBe(a);
  expect(called("append_chat").filter((r) => r.id !== a)).toEqual([]);
  expect(JSON.stringify(ui.entries)).not.toContain("B says");
  const sent = JSON.stringify(called("complete").at(-1).body.messages);
  expect(sent).toContain("answer in A");
  expect(sent).not.toContain("from B");
});

it("still opens another chat when nothing is running", async () => {
  const ui = await open();
  await send(ui, "first in A");
  rust.commands.read_chat = () => [chatB.meta, { type: "message", role: "user", content: "from B" }];
  await ui.openChat(chatB);
  expect(ui.chatId).toBe("B");
  expect(JSON.stringify(ui.entries)).toContain("from B");
});

it.each(["append_chat", "list_chats", "begin_task"])("stops a new chat's first task while it is still at %s", async (cmd) => {
  const ui = await open();
  const wait = held<unknown>();
  const before = rust.commands[cmd];
  const count = called(cmd).length;
  rust.commands[cmd] = () => wait.promise;
  const sending = send(ui, "tidy up");
  await vi.waitFor(() => expect(called(cmd).length).toBeGreaterThan(count));
  ui.stop();
  rust.commands[cmd] = before;
  wait.release(cmd === "list_chats" ? [chatB] : 1);
  await sending;

  expect(called("complete")).toEqual([]);
  expect(ui.entries.at(-1).text).toContain("已停止");
  expect([ui.busy, ui.stopping]).toEqual([false, false]);

  // The next message works as usual.
  await send(ui, "again");
  expect(called("complete")).toHaveLength(1);
});

it("stopping while a file is being checked opens no approval card and changes nothing", async () => {
  const ui = await open();
  const check = held<unknown>();
  rust.commands.complete = () => reply(use("delete_file", { path: "a.txt" }));
  rust.commands.file_id = () => check.promise;
  const sending = send(ui, "delete a.txt");
  await vi.waitFor(() => expect(called("file_id")).toHaveLength(1));
  ui.stop();
  check.release("id");
  // If a card opens, the run waits for it; approve so that the test ends.
  const card = vi.waitFor(() => expect(ui.asks).toHaveLength(1), { timeout: 200 }).then(() => (ui.answer(true), true), () => false);
  await sending;

  expect(await card).toBe(false);
  expect(called("delete_file")).toEqual([]);
  expect(ui.entries.at(-1).text).toContain("已停止");
});

const undos = (ui: any) => ui.entries.filter((e: any) => e.kind === "undo" && !e.done);

it("says what could not be undone, and lets the user try again or give up", async () => {
  const ui = await open();
  rust.commands.complete = () => reply(...(called("move_file").length ? [say("done")] : [use("move_file", { from: "a.txt", to: "m/a.txt" })]));
  await send(ui, "move it");
  const failure = { path: "m/a.txt", origin: "/w/a.txt", code: "NOT_SAME" };
  rust.commands.undo_task = () => ({ restored: 0, failed: [failure], unsure: [] });
  await ui.undo(undos(ui)[0]);
  const notice = ui.entries.findLast((e: any) => e.kind === "notice").text;
  expect(notice).toContain("m/a.txt");
  expect(notice).toContain("不是当初移过去的那个");
  expect(undos(ui)).toMatchObject([{ task: 1, count: 1, retry: true }]);

  rust.commands.undo_task = () => ({ restored: 1, failed: [], unsure: [] });
  await ui.undo(undos(ui)[0]);
  expect(called("undo_task").map((a) => a.task)).toEqual([1, 1]);
  expect(undos(ui)).toEqual([]);
});

it("offers what could not be undone again after a restart, until the user gives up", async () => {
  rust.commands.undo_offers = () => [
    { task: 1, chat: "B", count: 1, unsure: [], failed: ["a.txt"] },
    { task: 2, chat: "C", count: 3, unsure: [], failed: [] },
  ];
  const ui = await open();
  await vi.waitFor(() => expect(undos(ui)).toHaveLength(2));
  expect(ui.entries[0].text).toContain("a.txt");
  expect(undos(ui)).toMatchObject([{ task: 1, retry: true }, { task: 2, retry: false }]);
  await ui.giveUp(undos(ui)[0]);
  expect(called("give_up_undo")).toEqual([{ task: 1 }]);
  expect(undos(ui)).toMatchObject([{ task: 2 }]);
});

it("keeps the undo button when undoing breaks off", async () => {
  const ui = await open();
  rust.commands.complete = () => reply(...(called("move_file").length ? [say("done")] : [use("move_file", { from: "a.txt", to: "b.txt" })]));
  await send(ui, "move it");
  rust.commands.undo_task = () => Promise.reject("broken");
  await ui.undo(undos(ui)[0]);
  expect(undos(ui)).toHaveLength(1);
  expect(ui.entries.at(-1).text).toContain("broken");
});
