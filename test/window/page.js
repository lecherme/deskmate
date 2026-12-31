// Runs inside the app's window. Asks run.mjs what to do next, does it, and answers with what is
// on the screen. It goes through the app's own model request, the only way out of the window.
(async () => {
  const visible = (b) => b.offsetParent && !b.disabled;
  const find = (label) => [...document.querySelectorAll("button")].find((b) => visible(b) && (b.getAttribute("aria-label") === label || b.textContent.includes(label)));
  const seen = () => ({ screen: document.querySelector(".log")?.innerText ?? "", buttons: [...document.querySelectorAll("button")].filter(visible).map((b) => b.getAttribute("aria-label") ?? b.textContent.trim()) });
  let answer = { ready: navigator.userAgent, url: location.href, loopsOverStreams: Symbol.asyncIterator in ReadableStream.prototype };
  for (;;) {
    // Pressing stop also cancels this request; then simply ask again.
    const todo = await window.__TAURI_INTERNALS__.invoke("complete", { body: { page: { ...answer, ...seen() } } }).catch(() => ({}));
    answer = {};
    if (todo.say) {
      const box = document.querySelector("form input");
      box.value = todo.say;
      box.dispatchEvent(new Event("input"));
      await new Promise((r) => setTimeout(r, 50));
      find("发送")?.click();
    } else if (todo.click) {
      const button = find(todo.click);
      button?.click();
      answer.clicked = Boolean(button);
    }
    await new Promise((r) => setTimeout(r, 100));
  }
})();
