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

Production URL after deploy: **`https://api.zhongli.dev/`** (also `/api-zhongli`).

```bash
cd cloudflare
npx wrangler dev      # local
npx wrangler deploy   # secrets + zone zhongli.dev on Cloudflare
```
