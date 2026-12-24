# deskmate

A practice project: a hand-written WorkBuddy/Cowork-style desktop agent, built to see how far a from-scratch replica can get. Reference implementations (read for ideas, don't copy): DeepSeek Harness `deepseek-ai/deepseek-harness`, OpenClaw `openclaw/openclaw`, Open Cowork `OpenCoworkAI/open-cowork`, MiniMax Code `MiniMax-AI/minimax-code` (its technical report covers harness design for MiniMax models).

## Decisions
- Target users are non-coders: the product is a Tauri + Vue + TypeScript desktop app. Tauri over Electron to save disk and memory; no bundled Node.js. The agent loop runs as TS in the webview; a thin Rust side owns file operations, the workspace path guard, model requests and the API key. The CLI (`src/cli.ts`) is only a dev harness.
- One model adapter in Anthropic Messages format (`src/core/model.ts`). MiniMax, DeepSeek, Kimi and GLM all expose Anthropic-compatible endpoints.
- The app uses **MiniMax-M4**. **MiniMax-M3**, a mid-tier model, stays as the comparison model in evals: the harness should also work on it. Design for these, not Claude: narrow tools, structured errors, short context. Keep thinking blocks intact between tool calls.
- The agent's working folder defaults to `~/.deskmate/workspace` and stays outside this repo.

## Commands
- `npm test`: vitest, with a scripted fake model and no network.
- `npm run typecheck`
- `npm run tauri dev` runs the desktop app; `npm run tauri build` packages it. `cargo test` in `src-tauri/` runs the Rust tests.
- The `build` workflow on GitHub Actions makes a macOS arm64 dmg (artifact on the run page). It is started by hand; day to day, use `npm run tauri dev` on the Mac. It is ad-hoc signed, so macOS blocks the first open.
- `npm run agent -- --provider minimax --model MiniMax-M4 "<task>"` runs a live task. Optional: `--workspace <dir>`, `--mode plan|craft` (default craft), `--yes` (approve every delete/overwrite without asking).

## Keys
- Keys come from env vars (`MINIMAX_API_KEY`, `KIMI_API_KEY`, `GLM_API_KEY`, `DEEPSEEK_API_KEY`). Never commit them, never paste them in chat, and never place them inside an agent workspace.
- Before wiring a new key into the app, ask whether it is pay-as-you-go or a Coding Plan. Coding Plans may forbid use outside coding tools.
- The desktop app takes the key in its window. Packaged builds remember it in the system password store (macOS Keychain, via the `keyring` crate), never in a file. Dev builds never touch that store, since macOS would ask for permission after every rebuild; they read `MINIMAX_API_KEY` or `.env.local` in the repo root (gitignored). Once a key is set the UI shows no key controls; the form returns when the user asks in chat (`ui/key-talk.ts`, matched locally so a pasted key is never sent) or the API answers 401.
- Verified base URLs: MiniMax (`api.minimaxi.com/anthropic`) and DeepSeek (official docs). Kimi and GLM are unverified until a live call succeeds.

## Milestones
- [x] M1: core loop, fs tools with workspace guard, and 10 tests. A live 8-step file-organizing task passed on MiniMax-M3.
- [x] M2: harness. Tools have a `kind` (read/write/destructive). `delete_file` is destructive and needs approval (denied by default), and so does `write_file` when it would overwrite. `move_file` runs without asking because it never overwrites; the app offers an undo button after the turn (`undo_moves` in Rust), and the model is told when the user undoes. Plan mode refuses every tool that is not `read`; the prompt and tool list stay the same so the prefix cache survives, and a note in front of the task explains it. The loop guard warns on the 3rd identical consecutive tool turn and stops on the 5th; no per-tool frequency cap, since that would flag batch moves. 23 tests. Live on MiniMax-M3: plan run left files untouched, craft run moved files and deleted .tmp files, and a denied delete was not retried.
- [ ] M3: Tauri + Vue UI (chat, workspace picker, live tool trace, settings for model and key), packaged installer. Done so far: chat with follow-ups, live tool trace, one approval card per model turn (per-file checkboxes), key kept in the Keychain. `ui/agent.ts` runs the loop from `src/core`; tools are in `src-tauri/src/fs_tools.rs`, mirroring `src/tools/fs.ts` with shared specs in `src/tools/fs-specs.ts`. Shared folders: `src-tauri/src/access.rs` decides every path. The user adds folders through the system picker (read-only at first; making one writable needs a system dialog), kept in `folders.json` in the app config dir. Dotfiles are never listed or opened, partly because this repo's `.env.local` may sit inside a shared folder. Chats: one JSONL file each in the app data dir (`src-tauri/src/chats.rs`), a `meta` line then every message as it happens. `ui/transcript.ts` draws both live and reopened chats from those messages, and `repairHistory` makes cut-short turns valid to continue. No database; build an index from the files if listing gets slow. Stop button: aborts the model request, skips tools that have not started, and tells the model. A chat's system prompt never changes once it starts, so MiniMax's prefix cache keeps working (cached input is about 6% of the price); facts that change mid-chat go in front of the next user message (`ui/notes.ts`). Long chats are not compacted yet; when adding that, keep a way to search the full JSONL history. Answers are Markdown (`ui/markdown.ts`): raw HTML is escaped, images are off and links are not clickable, because the text may come from an untrusted file. Plan mode: the 先出计划 switch, then a 按计划做 button that runs the plan with normal approvals. Missing: model setting.
- [ ] M4: skills (`skills/*/SKILL.md`, loaded on demand) and Office docs (pptx/docx/xlsx).
- [ ] M5: scheduled tasks plus standing orders. Self-learning reviews that propose skill drafts, applied only after approval and undoable.
- [ ] M6: eval suite (normal tasks, escape attempts, loops, tool failures), scored on MiniMax with cost per accepted task.
- [ ] M7: Feishu bot remote control.
