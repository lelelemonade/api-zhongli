# Agent / AI context — api-zhongli

Concise orientation for coding assistants working in this repository.

## What this is

Cloudflare Worker credentials/API for [zhongli.dev](https://zhongli.dev): R2 temp credentials for stickers, passkey admin sessions, and Languages vocabulary on D1. Production: `https://api.zhongli.dev/`. Human setup lives in [README.md](./README.md) and [docs/CLOUDFLARE.md](./docs/CLOUDFLARE.md).

## Layout

| Path | Role |
|------|------|
| `src/` | Rust Worker (`workers-rs` + wrangler); fat features live under `src/{auth,explain,finance,languages,usage}/` (file-split via `include!`, same module namespace) |
| `migrations/` | D1 SQL migrations |
| `docs/CLOUDFLARE.md` | Secrets, local dev, deploy |
| `.github/workflows/deploy-cloudflare.yml` | Deploy on push to `main` |
| `skills/` | Project-owned agent skills (source for `npx skills add ./skills`) |
| `skills-lock.json` | Lockfile for [`npx skills`](https://skills.sh) installs |

## Commands

- **Local:** `npm install && npx wrangler dev`
- **Manual deploy:** `npx wrangler deploy` (usually prefer CI)

## Agent skills

This repo is ready for the skills package manager; no skills are installed yet.

```bash
npx skills list
npx skills add <owner/repo> --skill <name> -a '*' -y --no-gitignore   # remote
npx skills init my-skill && mv my-skill skills/ && npx skills add ./skills --skill my-skill -a '*' -y --no-gitignore
npx skills install   # restore from skills-lock.json
```

Canonical installs land in `.agents/skills/`; commit `skills-lock.json` with any project skills.
## Feature workflow (required)

For features/fixes that change the repo, follow the gated flow in [`.cursor/rules/feature-workflow.mdc`](./.cursor/rules/feature-workflow.mdc) (`alwaysApply: true`):

1. **Clarify** unclear scope before any edits (prefer `AskQuestion`; else lettered options in chat).
2. Work in a **separate git worktree** + branch; commit there.
3. When finished, offer a **Create PR** confirmation and wait — only then push/`gh pr create`.
4. After related PRs are merged, offer a **remove worktrees** confirmation; on yes, remove those worktrees/branches and return to the main checkout.

## Conventions

- Prefer focused diffs; avoid unrelated refactors.
- Never commit secrets (`WEBAUTHN_*`, `SESSION_SECRET`, R2 keys, Cloudflare tokens).
- Keep Worker error handling and auth gates consistent with existing `/auth/*`, `/write`, and `/languages/*` patterns.
