# api-zhongli

Credentials API for the personal site stickers flow. Two backends share one JSON contract:

- **AWS Lambda** (root crate) — STS AssumeRole → temp S3 keys for `storage-zhongli-dev`
- **Cloudflare Worker** (`cloudflare/`) — R2 Temporary Credentials API → temp R2 keys

See [docs/CLOUDFLARE.md](docs/CLOUDFLARE.md) for Cloudflare setup, secrets, and deploy.

## Layout

```
├── src/                 # AWS Lambda (cargo lambda)
├── shared/              # Shared response types + path helpers
├── cloudflare/          # Rust Worker (workers-rs + wrangler)
├── docs/CLOUDFLARE.md
└── .github/workflows/deploy.yml   # AWS only
```

## AWS (unchanged)

```bash
cargo test
cargo lambda build --release --arm64
cargo lambda deploy api-zhongli
```

CI: push to `main` runs `.github/workflows/deploy.yml`.

## Cloudflare

Production URL: **`https://api.zhongli.dev/`** (also `/api-zhongli`).

CI: push to `main` runs `.github/workflows/deploy-cloudflare.yml` (needs GitHub secrets `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_API_TOKEN`, `R2_ACCESS_KEY_ID`, plus `WEBAUTHN_CREDENTIAL_JSON` and `SESSION_SECRET` for admin write — see [docs/CLOUDFLARE.md](docs/CLOUDFLARE.md) §6).

Public `POST /` mints **read-only** R2 credentials. Write credentials require a passkey session (`/auth/*` + `POST /write`).

```bash
cd cloudflare
npm install           # pins wrangler 4.x
npx wrangler dev      # local
npx wrangler deploy   # manual; usually use GitHub Actions
```

Dashboard Git notes (see [docs/CLOUDFLARE.md](docs/CLOUDFLARE.md) §3.0):

- “Could not detect a directory containing static files” → use a **Worker** project; Root directory `cloudflare` (or `/` with repo-root `wrangler.toml`).
- `cargo: not found` → Workers Builds has no Rust; `[build]` bootstraps via `scripts/cf-worker-build.sh` (or use GitHub Actions).
