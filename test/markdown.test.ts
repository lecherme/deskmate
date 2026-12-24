import { expect, it } from "vitest";
import { toHtml } from "../ui/markdown.js";

it("formats bold, lists and tables", () => {
  expect(toHtml("- **a** b")).toContain("<li><strong>a</strong> b</li>");
  expect(toHtml("| 文件 | 大小 |\n|---|---|\n| a | 1 |")).toContain("<td>a</td>");
});

it("formats bold next to Chinese punctuation", () => {
  expect(toHtml("**注意：**先备份")).toContain("<strong>注意：</strong>先备份");
  expect(toHtml("把**“合同”**移走")).toContain("<strong>“合同”</strong>");
});

it("keeps single line breaks", () => {
  expect(toHtml("第一行\n第二行")).toContain("<br>");
});

it("never lets text from a file become live HTML", () => {
  const html = toHtml('<img src=x onerror=alert(1)>\n\n<script>alert(1)</script>\n\n![x](https://evil.test/?d=1)\n\n[a](javascript:alert(1))');
  expect(html).not.toMatch(/<(img|script|a)\b/i);
});

it("shows where a link goes instead of making it clickable", () => {
  expect(toHtml("[官网](https://a.test/?x=1&y=2)")).toBe("<p>官网（https://a.test/?x=1&amp;y=2）</p>\n");
  expect(toHtml("<https://a.test>")).toBe("<p>https://a.test</p>\n");
  expect(toHtml("[报告.txt](docs/a.txt)")).toBe("<p>报告.txt</p>\n");
});
