import { expect, it } from "vitest";
import { isKeyTalk } from "../ui/key-talk.js";

it("recognizes requests to change the key, and pasted keys", () => {
  for (const t of ["换个 key", "我要修改key", "重新设置一下 API key", "key 过期了", "密钥换一下", "change my api key", `用这个 sk-api-${"x".repeat(30)}`]) {
    expect(isKeyTalk(t), t).toBe(true);
  }
});

it("leaves ordinary tasks alone", () => {
  for (const t of ["把报告改名", "把 key.txt 改名为 a.txt", "整理 keynote 文件", "换个文件夹放 monkey 图片", "key 是什么意思"]) {
    expect(isKeyTalk(t), t).toBe(false);
  }
});
