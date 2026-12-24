<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { nextTick, onMounted, ref } from "vue";

const files = ref("");
const prompt = ref("");
const answer = ref("");
const busy = ref(false);
const keyInput = ref("");
const hasKey = ref(true);
const promptBox = ref<HTMLInputElement>();

onMounted(async () => {
  hasKey.value = await invoke<boolean>("has_key");
  files.value = await invoke<string>("list_dir", { path: "." }).catch((e) => `出错了：${e}`);
});

async function saveKey() {
  await invoke("set_key", { key: keyInput.value });
  keyInput.value = "";
  hasKey.value = await invoke<boolean>("has_key");
  await nextTick();
  promptBox.value?.focus();
}

async function ask() {
  busy.value = true;
  answer.value = "";
  answer.value = await invoke<string>("ask_model", { prompt: prompt.value }).catch((e) => `出错了：${e}`);
  busy.value = false;
}
</script>

<template>
  <main>
    <h1>deskmate</h1>
    <h2>工作文件夹</h2>
    <pre>{{ files }}</pre>
    <template v-if="!hasKey">
      <h2>MiniMax API key</h2>
      <form @submit.prevent="saveKey">
        <input v-model="keyInput" type="password" autocomplete="off" placeholder="粘贴 key，按回车" />
        <button :disabled="!keyInput.trim()">确定</button>
      </form>
      <p>只保存在内存里，关闭应用后需要重新输入。</p>
    </template>
    <h2>问一句 <button v-if="hasKey" type="button" @click="hasKey = false">更换 key</button></h2>
    <form @submit.prevent="ask">
      <input ref="promptBox" v-model="prompt" :disabled="!hasKey" placeholder="输入问题，按回车" />
      <button :disabled="busy || !prompt">{{ busy ? "等待中…" : "发送" }}</button>
    </form>
    <pre v-if="answer">{{ answer }}</pre>
  </main>
</template>

<style>
:root { color-scheme: light dark; font-family: system-ui, sans-serif; }
main { max-width: 640px; margin: 0 auto; padding: 16px; }
h2 { font-size: 1rem; }
pre { white-space: pre-wrap; border: 1px solid #8886; border-radius: 6px; padding: 12px; }
form { display: flex; gap: 8px; }
input { flex: 1; padding: 8px; }
</style>
