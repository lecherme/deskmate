import { expect, it } from "vitest";
import { short } from "../ui/transcript.js";

const folder = (path: string) => ({ path, name: path.split("/").pop()!, writable: true });
const names = (...paths: string[]) => {
  const folders = [folder("/h/.deskmate/workspace"), ...paths.map(folder)];
  return paths.map((p) => short(`${p}/a.txt`, folders));
};

it("tells shared folders with the same name apart, and keeps other names short", () => {
  expect(names("/h/工作/项目", "/h/私人/项目", "/h/照片")).toEqual(["工作/项目/a.txt", "私人/项目/a.txt", "照片/a.txt"]);
  // As far up as it takes, and from the top if need be.
  expect(names("/h/甲/2026/项目", "/h/乙/2026/项目")).toEqual(["甲/2026/项目/a.txt", "乙/2026/项目/a.txt"]);
  expect(names("/x/项目", "/h/x/项目")).toEqual(["/x/项目/a.txt", "h/x/项目/a.txt"]);
  // 工作/项目 would also be a folder inside the shared 工作.
  expect(names("/h/工作/项目", "/h/私人/项目", "/别处/工作")).toEqual(["h/工作/项目/a.txt", "私人/项目/a.txt", "工作/a.txt"]);
});

it("keeps the folder itself and the workspace as they were", () => {
  const folders = [folder("/h/.deskmate/workspace"), folder("/h/工作/项目"), folder("/h/私人/项目")];
  expect(short("/h/私人/项目", folders)).toBe("私人/项目");
  expect(short("/h/.deskmate/workspace/项目/a.txt", folders)).toBe("项目/a.txt");
  expect(short("/other/a.txt", folders)).toBe("/other/a.txt");
});
