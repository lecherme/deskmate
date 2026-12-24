<script setup lang="ts">
import { computed, ref } from "vue";
import type { Folder } from "./notes.js";
import type { ChatInfo } from "./chats.js";

const props = defineProps<{ chats: ChatInfo[]; folders: Folder[]; current: string; busy: boolean }>();
const emit = defineEmits<{ new: [folder: Folder]; open: [chat: ChatInfo]; remove: [chat: ChatInfo] }>();
const confirming = ref("");

// One group per shared folder, then folders that are no longer shared but still have chats.
const groups = computed(() => {
  const all = props.folders.map((f, i) => ({ path: f.path, name: i ? f.name : "工作文件夹", folder: f as Folder | undefined, chats: [] as ChatInfo[] }));
  for (const c of props.chats) {
    let g = all.find((g) => g.path === c.meta.folder.path);
    if (!g) all.push((g = { path: c.meta.folder.path, name: `${c.meta.folder.name}（已移除）`, folder: undefined, chats: [] }));
    g.chats.push(c);
  }
  return all;
});

function remove(chat: ChatInfo) {
  if (confirming.value !== chat.id) return void (confirming.value = chat.id);
  confirming.value = "";
  emit("remove", chat);
}
</script>

<template>
  <nav class="sidebar" aria-label="历史对话">
    <section v-for="g in groups" :key="g.path">
      <div class="group">
        <span class="group-name" :title="g.path">{{ g.name }}</span>
        <button v-if="g.folder" type="button" class="quiet tiny" :disabled="busy" :aria-label="`在${g.name}里开始新对话`" @click="emit('new', g.folder)">＋ 新对话</button>
      </div>
      <div v-for="c in g.chats" :key="c.id" class="chat" :class="{ current: c.id === current }" @mouseleave="confirming = ''">
        <button type="button" class="quiet title" :disabled="busy" :aria-current="c.id === current" :title="new Date(c.updated).toLocaleString()" @click="emit('open', c)">{{ c.meta.title }}</button>
        <button type="button" class="quiet tiny remove" :class="{ sure: confirming === c.id }" :disabled="busy" :aria-label="`删除对话 ${c.meta.title}`" @click="remove(c)">
          {{ confirming === c.id ? "确定删除" : "✕" }}
        </button>
      </div>
    </section>
  </nav>
</template>

<style>
.sidebar { width: 230px; flex: none; height: 100vh; overflow: auto; padding: 14px 8px; background: var(--color-surface); display: flex; flex-direction: column; gap: 16px; }
.group { display: flex; align-items: center; justify-content: space-between; gap: 6px; padding: 0 4px 4px 10px; font-size: 0.8rem; color: var(--color-text-secondary); }
.group-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.chat { display: flex; align-items: center; border-radius: 10px; }
.chat:hover, .chat.current { background: var(--color-hover); }
button.title { flex: 1; min-width: 0; padding: 6px 10px; text-align: left; font-size: 0.9rem; color: var(--color-text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
button.remove { margin-right: 4px; opacity: 0; }
.chat:hover .remove, .remove:focus-visible { opacity: 1; }
button.remove.sure { color: var(--color-error); }
@media (max-width: 759px) { .sidebar { position: absolute; z-index: 2; top: 48px; height: calc(100vh - 48px); box-shadow: var(--shadow); } }
</style>
