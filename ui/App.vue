<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { onMounted, ref } from "vue";

const files = ref("");
const prompt = ref("");
const answer = ref("");
const busy = ref(false);

onMounted(async () => {
  files.value = await invoke<string>("list_dir", { path: "." }).catch((e) => `出错了：${e}`);
});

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
    <h2>问一句</h2>
    <form @submit.prevent="ask">
      <input v-model="prompt" autofocus placeholder="输入问题，按回车" />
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
