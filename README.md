# api-zhongli

Credentials API for the personal site stickers flow. Cloudflare Worker only:

- Mints short-lived **R2** credentials (S3-compatible) for bucket `storage-zhongli`
- Public `POST /` / `POST /api-zhongli` → **read-only**
- Write credentials require a passkey session (`/auth/*` + `POST /write`)
- Languages vocabulary lives in Cloudflare D1 (`LanguagesDB` / `zhongli-languages`) behind `/languages/*`

See [docs/CLOUDFLARE.md](docs/CLOUDFLARE.md) for setup, secrets, and deploy.

## Layout

```
├── shared/              # Response types + path helpers
├── cloudflare/          # Rust Worker (workers-rs + wrangler)
├── docs/CLOUDFLARE.md
└── .github/workflows/deploy-cloudflare.yml
```

## Deploy / develop

Production URL: **`https://api.zhongli.dev/`** (also `/api-zhongli`).

CI: push to `main` runs `.github/workflows/deploy-cloudflare.yml` (needs GitHub secrets `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_API_TOKEN`, `R2_ACCESS_KEY_ID`, plus `WEBAUTHN_CREDENTIAL_JSON` and `SESSION_SECRET` for admin write — see [docs/CLOUDFLARE.md](docs/CLOUDFLARE.md) §6).

```bash
cd cloudflare
npm install           # pins wrangler 4.x
npx wrangler dev      # local
npx wrangler deploy   # manual; usually use GitHub Actions
```

Dashboard Git notes (see [docs/CLOUDFLARE.md](docs/CLOUDFLARE.md) §3.0):

- “Could not detect a directory containing static files” → use a **Worker** project; Root directory `cloudflare` (or `/` with repo-root `wrangler.toml`).
- `cargo: not found` → Workers Builds has no Rust; `[build]` bootstraps via `scripts/cf-worker-build.sh` (or use GitHub Actions).
