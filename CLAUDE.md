# deskmate

A practice project: a hand-written WorkBuddy/Cowork-style desktop agent, built to see how far a from-scratch replica can get. Reference implementations (read for ideas, don't copy): DeepSeek Harness `deepseek-ai/deepseek-harness`, OpenClaw `openclaw/openclaw`, Open Cowork `OpenCoworkAI/open-cowork`.

## Decisions
- Target users are non-coders: the product is an Electron + Vue + TypeScript desktop app. The CLI (`src/cli.ts`) is only a dev harness.
- One model adapter in Anthropic Messages format (`src/core/model.ts`). MiniMax, DeepSeek, Kimi and GLM all expose Anthropic-compatible endpoints.
- Main dev and eval model: **MiniMax-M3**, a mid-tier model. Design for it, not Claude: narrow tools, structured errors, short context. Keep thinking blocks intact between tool calls.
- The agent's working folder defaults to `~/.deskmate/workspace` and stays outside this repo.

## Commands
- `npm test`: vitest, with a scripted fake model and no network.
- `npm run typecheck`
- `npm run agent -- --provider minimax --model MiniMax-M3 "<task>"` runs a live task. Optional: `--workspace <dir>`.

## Keys
- Keys come from env vars (`MINIMAX_API_KEY`, `KIMI_API_KEY`, `GLM_API_KEY`, `DEEPSEEK_API_KEY`). Never commit them, never paste them in chat, and never place them inside an agent workspace.
- Before wiring a new key into the app, ask whether it is pay-as-you-go or a Coding Plan. Coding Plans may forbid use outside coding tools.
- Verified base URLs: MiniMax (`api.minimaxi.com/anthropic`) and DeepSeek (official docs). Kimi and GLM are unverified until a live call succeeds.

## Milestones
- [x] M1: core loop, fs tools with workspace guard, and 10 tests. A live 8-step file-organizing task passed on MiniMax-M3.
- [ ] M2: harness. Add `move_file`/`delete_file` behind approval, a loop guard (see Open Cowork `agent-runner-loop-guard.ts`), and Plan (read-only) vs Craft mode. Known gap from the live run: with no move tool, the agent copied files instead of moving them.
- [ ] M3: Electron + Vue UI (chat, workspace picker, live tool trace, settings for model and key), packaged installer.
- [ ] M4: skills (`skills/*/SKILL.md`, loaded on demand) and Office docs (pptx/docx/xlsx).
- [ ] M5: scheduled tasks plus standing orders. Self-learning reviews that propose skill drafts, applied only after approval and undoable.
- [ ] M6: eval suite (normal tasks, escape attempts, loops, tool failures), scored on MiniMax with cost per accepted task.
- [ ] M7: Feishu bot remote control.
