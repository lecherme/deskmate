// Turns the model's Markdown into HTML for the chat. The model may repeat text from an
// untrusted file, so raw HTML is escaped, images never load and links can't be clicked:
// loading or opening an address could leak what was read, or replace the app's own page.
import MarkdownIt from "markdown-it";
import cjkFriendly from "markdown-it-cjk-friendly";

// Without cjkFriendly, **重点：**后面 keeps its asterisks: the standard rules expect spaces between words.
const md = new MarkdownIt({ html: false, breaks: true }).use(cjkFriendly).disable("image");

// Show where a web link goes instead of making it clickable.
md.renderer.rules.link_open = () => "";
md.renderer.rules.link_close = (tokens, i) => {
  const open = tokens.slice(0, i).reverse().find((t) => t.type === "link_open")!;
  const href = String(open.attrGet("href"));
  const isWeb = /^(https?|mailto):/i.test(href);
  return isWeb && open.markup !== "autolink" ? `（${md.utils.escapeHtml(href)}）` : "";
};

export const toHtml = (text: string) => md.render(text);
