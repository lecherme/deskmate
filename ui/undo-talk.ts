// Tells the user which files an undo could not restore, why, and what to do about it.
// `now`: where the file is after the undo. See Undone in src-tauri/src/undo_log.rs.
export type Failure = { path: string; origin: string; code: string; now: string | null };
export type Undone = { restored: number; back: { path: string; now: string | null }[]; failed: Failure[]; unsure: string[] };
export type Offer = { task: number; chat: string; count: number; unsure: string[]; failed: string[] };

// The outcome in one line.
export function outcome({ restored, failed, unsure }: Undone): string {
  const rest = [failed.length && `${failed.length} 处没能还原`, unsure.length && `${unsure.length} 处说不准`].filter(Boolean).join("，");
  return restored ? `已撤销 ${restored} 处改动${rest && `，还有 ${rest}`}。` : "没能还原，一处也没成功。";
}

const REASONS: Record<string, (origin: string) => string> = {
  CHANGED: () => "你后来改过或移走了它，我没有动。想要原来的版本，可以去废纸篓里找",
  NOT_SAME: (origin) => `这里现在的文件不是当初移过去的那个（也可能是别的软件重新保存过），我没有动。要还原，请自己把对的那个移回 ${origin}`,
  NOT_OURS: () => "内容虽然一样，但这不是当初写的那个文件（可能是你自己新建或重新保存的），我没有动。不想要它，可以自己删掉；如果当初替换过旧文件，旧的在废纸篓里",
  NO_RECORD: () => "这条撤销记录是旧版本留下的，没法确认这就是当初写的那个文件，我没有动。不想要它，可以自己删掉；如果当初替换过旧文件，旧的在废纸篓里",
  NOT_FOUND: (origin) => `它已经不在这里了。找到后可以自己移回 ${origin}`,
  ALREADY_EXISTS: (origin) => `${origin} 已经有一个同名文件，我没有盖掉它。先把那个改名或移走，再试一次`,
  TRASH_FAILED: () => "现在的版本没能放进废纸篓，所以先没动。可以再试一次",
  NO_BACKUP: () => "备份读不到，或已经不是原来的内容，所以先没动。可以去废纸篓里找原来的版本",
  MOVE_UNSUPPORTED: (origin) => `这个磁盘不支持安全地移动，请自己移回 ${origin}`,
  READ_ONLY: () => "这个文件夹现在是只读的。在下面的“能看到”里允许修改，再试一次",
  NOT_ALLOWED: () => "这个文件夹已经不在共享里了。重新添加并允许修改，再试一次",
  WAITS: () => "要等同一个文件后面的改动先还原，再试一次就会接着做",
};
const OTHER = () => "没能写回去。看看磁盘是不是满了、没连上，或不能修改，再试一次";

export const explain = (failed: Failure[], short: (path: string) => string) =>
  `有 ${failed.length} 处没能还原：\n${failed.map((f) => `• ${short(f.path)}：${(REASONS[f.code] ?? OTHER)(short(f.origin))}。`).join("\n")}`;
