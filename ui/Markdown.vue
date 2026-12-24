<script setup lang="ts">
// Its own component so typing in the prompt box doesn't parse every answer again.
import { toHtml } from "./markdown.js";
defineProps<{ text: string }>();
</script>

<template>
  <div class="markdown" v-html="toHtml(text)"></div>
</template>

<style>
.markdown { overflow-wrap: anywhere; }
.markdown > :first-child { margin-top: 0; }
.markdown > :last-child { margin-bottom: 0; }
.markdown :is(p, ul, ol, blockquote, table, pre) { margin: 0 0 10px; }
.markdown :is(h1, h2, h3, h4, h5, h6) { margin: 18px 0 6px; font-size: 1rem; font-weight: 600; }
.markdown h1 { font-size: 1.2rem; }
.markdown h2 { font-size: 1.1rem; }
.markdown :is(ul, ol) { padding-left: 1.5em; }
.markdown li > :is(p, ul, ol) { margin-bottom: 2px; }
.markdown blockquote { padding-left: 12px; border-left: 3px solid var(--color-border); color: var(--color-text-secondary); }
.markdown hr { border: 0; border-top: 1px solid var(--color-border); margin: 14px 0; }
.markdown code { font: 0.87em ui-monospace, monospace; background: var(--color-surface); border-radius: 5px; padding: 2px 5px; }
.markdown pre { background: var(--color-surface); border-radius: 10px; padding: 10px 14px; max-height: none; }
.markdown pre code { font-size: inherit; padding: 0; }
/* A wide table scrolls by itself instead of stretching the chat. */
.markdown table { display: block; width: max-content; max-width: 100%; overflow: auto; border-collapse: collapse; overflow-wrap: normal; }
.markdown :is(th, td) { padding: 6px 14px 6px 0; border-bottom: 1px solid var(--color-border); text-align: left; vertical-align: top; }
.markdown th { font-weight: 600; white-space: nowrap; }
</style>
