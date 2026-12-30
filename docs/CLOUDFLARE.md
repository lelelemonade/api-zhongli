# Cloudflare Worker (R2 credentials API)

This repo is a single Cloudflare Worker (crate `api-zhongli`) that mints short-lived R2 credentials for the stickers flow on [zhongli.dev](https://zhongli.dev).

Response contract for the frontend:

```json
{
  "access_key_id": "...",
  "secret_access_key": "...",
  "session_token": "...",
  "expiration": "2026-03-07T12:00:00+00:00"
}
```

**Production host:** `https://api.zhongli.dev`

| Method | Paths |
|--------|--------|
| `POST` / `OPTIONS` | `/`, `/api-zhongli` → **object-read-only** temp credentials (public) |
| `POST` / `OPTIONS` | `/write`, `/api-zhongli/write` → **object-read-write** (requires admin Bearer session) |
| `GET` | `/auth/assertion-options` → WebAuthn challenge for the stored passkey |
| `POST` | `/auth/verify` → verify assertion, return session token |
| `GET` | `/auth/session` → check Bearer session |
| `GET` | `/auth/register` → one-time helper page that prints `WEBAUTHN_CREDENTIAL_JSON` |
| `GET` | `/usage` → admin free-tier usage snapshot (Azure Translator chars + Cloudflare GraphQL meters + Gemini RPM/TPM/RPD per model) |
| `GET` | `/languages/stats`, `/languages/words`, `/languages/words/:id`, `/languages/wiktionary` → public vocabulary read (words sorted by `frequency_rank`, most common first) |
| `POST` | `/languages/translate` → Azure Translator F0 proxy (admin; D1-cached; EN/DE → `zh-Hans` by default) |
| `GET` | `/languages/explain/models` → curated Gemini free-tier catalog for the vocab coach picker (admin) |
| `POST` | `/languages/explain` → Gemini + Azure hybrid vocab coach; input zh/de/en/ja with language detection (admin; optional `model`) |
| `POST` | `/languages/frequency` → admin batch update of `frequency_rank` (see `scripts/backfill-frequency.mjs`) |
| `POST` / `PATCH` / `DELETE` | `/languages/*` mutating routes → admin Bearer session (import, links, learned, create) |
| `POST` | `/finance/write` → **object-read-write** temp credentials scoped to `R2_FINANCE_PREFIX` (default `finance/`; admin Bearer) |
| `POST` | `/finance/import` → upsert parsed bank statement + transactions (admin; dedupes on `content_sha256`) |
| `GET` | `/finance/overview` → monthly spend+income, category breakdown, balances, merged subscriptions with per-month spend (admin) |
| `GET` | `/finance/statements`, `/finance/transactions` → list uploads / filterable ledger (admin) |
| `PATCH` | `/finance/transactions/:id` → edit `category` / `is_subscription` (admin) |
| `POST` | `/finance/transactions/bulk-patch` → batch edit `category` / `is_subscription` (admin) |
| `POST` | `/finance/transactions/classify` → Gemini (`gemini-3.5-flash-lite`) backfill of `Other` → Travel/Groceries/Rent/Electricity/Restaurant/Withdraw/Income (admin; never overwrites non-Other) |

Credentials come from the [R2 Temporary Credentials API](https://developers.cloudflare.com/api/resources/r2/subresources/temporary_credentials/methods/create/), scoped to `R2_PREFIX` (default `stickers/`) for stickers, or `R2_FINANCE_PREFIX` (default `finance/`) for Finance PDFs. Public callers only get sticker read; write and all `/finance/*` require a passkey-backed session.

**Languages D1:** binding `LanguagesDB` → database `zhongli-languages`. Apply migrations with `npx wrangler d1 migrations apply zhongli-languages --remote`. Stores lemmas, structured senses (glosses + examples), searchable alternate forms, grammar metadata, and translation links — definitions/audio are still proxied from Wiktionary. `words` is unique on `(language, lemma_search)` (migration `0009`). Enrichment progress is `words.version` vs code `WORD_ENRICH_TARGET_VERSION` (migration `0013`, formerly boolean `fixed`). List search uses FTS5 (`words_fts`, migration `0012`) plus a `(language, learned, frequency…)` index for empty-`q` paging. If `d1_migrations` is missing rows for schema that already exists, run `scripts/repair-d1-migration-history.sql` via `wrangler d1 execute … --file=…` before applying newer migrations.

**Languages KV:** binding `LANGUAGES_CACHE` caches `GET /languages/stats` for 24 hours (lazy refresh on miss; not invalidated on word writes). Also stores the word-fix cron UTC-day usage pause flag (`word_fix:usage_pause:YYYY-MM-DD`, TTL until next 00:00 UTC).

**Word-fix cron:** Paused by default (`crons = []` in `wrangler.toml`). Enable for a deploy via Actions → **Deploy Cloudflare Worker** → **Run workflow** → check **Enable word-fix cron** (sets `* * * * *`). When on, each tick first checks free-tier UTC-day usage via Cloudflare GraphQL (`workers_requests`, `d1_rows_read`, `d1_rows_written`): if **any** is ≥ **70%**, the cron writes a KV pause flag and skips enrich work for the rest of that UTC day (later ticks honor the flag without re-querying). GraphQL lookup failure is fail-open for that tick (log + run) but still honors an existing KV pause. Otherwise each tick runs `languages::run_scheduled_word_fix` and advances an id cursor in `app_state` (`word_fix_cursor`) up to **10** steps: `WHERE id > ? ORDER BY id LIMIT 1` (wraps to the first id). Rows whose `version` is already at `WORD_ENRICH_TARGET_VERSION` (code constant, currently **2**) are skipped; older rows get the full enrich path. For each stale word it may rewrite an inflected surface to its dictionary lemma (Wiktionary “form of”, plus DWDS for German), merge into an existing lemma row when needed, and keep the old surface in `word_forms` with the Wiktionary inflection label. It then rebuilds Chinese definitions + lemma-language examples into `word_senses` / `word_sense_examples` (multi-POS Wiktionary senses when present), corrects `pos`, stores DE verb principal parts / noun grammar in `metadata` + `word_forms`, refreshes EN/JA translation links (Azure Dictionary + Wiktionary), and stamps `version = TARGET`. New linked EN/JA stubs are created only when the source word’s `frequency_rank` is set and ≤ **10000** (NULL/unknown → no new stubs); stubs are insert-only (`version = 0`) and enriched on a later cursor pass. Cadence is 10 cursor steps/min to stay within Azure Translator F0, Wiktionary politeness, and D1 free-tier row reads. Requires the same Azure Translator secrets as `/languages/translate`. A later push to `main` (or a manual run with the box unchecked) redeploys with cron paused again.

**Usage panel (`GET /usage`):** Admin snapshot includes Azure Translator chars, Cloudflare GraphQL meters (Worker requests, **D1 rows read / written** for `zhongli-languages`, R2 storage + Class A/B), and a **`gemini`** block with per-model free-tier **RPM / TPM / RPD** (app-counted from this Worker’s explain + finance calls; limits mirrored from AI Studio Free tier). Free-plan D1 caps are 5M rows read / 100k rows written per UTC day.

The site talks to R2 with the S3-compatible API (`@aws-sdk/client-s3` in the browser). That SDK is a protocol client pointed at `*.r2.cloudflarestorage.com` — there is no Amazon AWS backend in this repo.

---

## 1. One-time Cloudflare setup

### 1.1 DNS / zone for `zhongli.dev`

1. `zhongli.dev` must be a zone on **Cloudflare DNS** (nameservers pointing at Cloudflare).
2. `wrangler.toml` already declares a **Workers custom domain** for `api.zhongli.dev`. On first `wrangler deploy`, Cloudflare creates the hostname record for the Worker.
3. Leave apex / `www` as you already host them (e.g. GitHub Pages); only `api` is claimed by this Worker.

If deploy fails with a zone/DNS error, confirm the domain is active in the same Cloudflare account you `wrangler login` with.

### 1.2 R2 bucket

1. Cloudflare Dashboard → **R2** → **Create bucket** (e.g. `storage-zhongli`).
2. Set **CORS** so the browser can talk to the S3-compatible endpoint from your site:

```json
[
  {
    "AllowedOrigins": [
      "https://zhongli.dev",
      "https://lelelemonade.github.io",
      "http://localhost:5173"
    ],
    "AllowedMethods": ["GET", "PUT", "HEAD", "POST"],
    "AllowedHeaders": ["*"],
    "ExposeHeaders": ["ETag"],
    "MaxAgeSeconds": 3600
  }
]
```

(`wrangler r2 bucket cors set …` also works if you prefer CLI.)

### 1.3 R2 API token (parent access key)

1. R2 → **Manage R2 API Tokens** → **Create API token**.
2. Permissions: **Object Read & Write** on the bucket above.
3. Save:
   - **Access Key ID** → Worker secret `R2_ACCESS_KEY_ID`
   - **Secret Access Key** → keep offline (not needed by this Worker; used only if you switch to local JWT signing later)

### 1.4 Cloudflare API token (calls temp-credentials API)

1. Dashboard → **My Profile** → **API Tokens** → **Create Token**.
2. Use a custom token with permission to create R2 temporary credentials, e.g. account **Workers R2 Storage** → **Edit** (or the R2 admin permission Cloudflare documents for this API).
3. Save the token value → Worker secret `CLOUDFLARE_API_TOKEN`.

### 1.5 Account ID

Dashboard right sidebar / Workers overview → **Account ID** → secret `CLOUDFLARE_ACCOUNT_ID`.

---

## 2. Configure the Worker

From the repo root:

```bash
# Non-secret vars (edit wrangler.toml or override):
#   R2_BUCKET=storage-zhongli
#   R2_PREFIX=stickers/
#   CREDENTIALS_TTL_SECONDS=3600

npx wrangler secret put CLOUDFLARE_ACCOUNT_ID
npx wrangler secret put CLOUDFLARE_API_TOKEN
npx wrangler secret put R2_ACCESS_KEY_ID
```

Local dev:

```bash
npm install
cp .dev.vars.example .dev.vars
# edit .dev.vars
rustup target add wasm32-unknown-unknown
npx wrangler dev
```

Smoke test (local):

```bash
curl -i -X POST http://127.0.0.1:8787/
curl -i -X POST http://127.0.0.1:8787/api-zhongli
curl -i -X OPTIONS http://127.0.0.1:8787/ \
  -H 'Origin: https://zhongli.dev' \
  -H 'Access-Control-Request-Method: POST'
```

---

## 3. Deploy

### 3.0 Cloudflare dashboard Git build (optional)

This is a **Worker**, not a Pages/static site. If the dashboard Root directory is `/` and there is no root `wrangler.toml`, `npx wrangler deploy` fails with:

`Could not detect a directory containing static files`

Recommended dashboard settings:

| Setting | Value |
|---------|-------|
| Project type | Worker (not Pages) |
| Root directory | `/` |
| Build command | None (Wrangler runs `[build]`) |
| Deploy command | `npx wrangler deploy` |

Workers Builds’ image has Node/npm but **not** Rust (`cargo: not found` if you only run `npx wrangler deploy`). The Wrangler `[build]` command runs [`scripts/cf-worker-build.sh`](../scripts/cf-worker-build.sh), which installs rustup + `wasm32-unknown-unknown` when cargo is missing, then runs `worker-build`.

First dashboard builds are slow (toolchain download). For faster, cached deploys prefer **GitHub Actions** (§3.1).

### 3.1 GitHub Actions (push to `main`)

Workflow: [`.github/workflows/deploy-cloudflare.yml`](../.github/workflows/deploy-cloudflare.yml).

Add these **GitHub repo secrets** (Settings → Secrets and variables → Actions):

| GitHub secret | Purpose |
|---------------|---------|
| `CLOUDFLARE_ACCOUNT_ID` | Account ID (deploy + Worker secret) |
| `CLOUDFLARE_API_TOKEN` | Token with **Workers Scripts Edit** (deploy) and permission to call R2 temp-credentials (Worker runtime) |
| `R2_ACCESS_KEY_ID` | R2 Access Key ID (Worker secret / `parentAccessKeyId`) |
| `WEBAUTHN_CREDENTIAL_JSON` | Optional until registered — public verifier for your passkey (see §6) |
| `SESSION_SECRET` | Optional until registered — HMAC secret (`openssl rand -base64 32`) |

On every push to `main` (or manual **workflow_dispatch**), CI builds and **deploys the Worker first**, then syncs secrets with `wrangler secret put` (required R2 secrets always; WebAuthn secrets only when set). Secrets must be applied after deploy — uploading them beforehand fails when the new Worker version is not yet live. Manual runs expose an **Enable word-fix cron** checkbox (off by default); pushes always deploy with cron paused.

Then check:

```bash
curl -sS -X POST "https://api.zhongli.dev/" | jq .
```

### 3.2 Manual deploy (optional)

Prerequisites: Rust `wasm32-unknown-unknown` target, Node/npm, Cloudflare login, zone `zhongli.dev` on the same account.

```bash
npm install
rustup target add wasm32-unknown-unknown
npx wrangler login          # once
npx wrangler secret put CLOUDFLARE_ACCOUNT_ID
npx wrangler secret put CLOUDFLARE_API_TOKEN
npx wrangler secret put R2_ACCESS_KEY_ID
npx wrangler secret put WEBAUTHN_CREDENTIAL_JSON
npx wrangler secret put SESSION_SECRET
npx wrangler deploy
```

Deploy attaches both:

- `https://api-zhongli.<subdomain>.workers.dev` (`workers_dev = true`)
- `https://api.zhongli.dev` (custom domain from `[[routes]]`)

```bash
curl -sS -X POST "https://api.zhongli.dev/" | jq .
curl -sS -X POST "https://api.zhongli.dev/api-zhongli" | jq .
```

You should see `access_key_id`, `secret_access_key`, `session_token`, `expiration` (read-only scope).

---

## 4. Frontend contract

In `lelelemonade.github.io`:

- `POST https://api.zhongli.dev/api-zhongli` → read/list credentials (no auth)
- Passkey probe on Stickers → `GET /auth/assertion-options` then `POST /auth/verify`
- Upload uses `POST https://api.zhongli.dev/write` with `Authorization: Bearer <session>`
- Browser uses `@aws-sdk/client-s3` (+ presigner) against the R2 S3-compatible endpoint

---

## 5. Secrets checklist

| Name | GitHub Actions secret | Worker secret | Purpose |
|------|----------------------|---------------|---------|
| `CLOUDFLARE_ACCOUNT_ID` | yes | yes (synced by CI) | Account ID / API path |
| `CLOUDFLARE_API_TOKEN` | yes | yes (synced by CI) | Deploy + `Authorization: Bearer …` at runtime |
| `R2_ACCESS_KEY_ID` | yes | yes (synced by CI) | `parentAccessKeyId` |
| `WEBAUTHN_CREDENTIAL_JSON` | optional | yes (synced by CI when set) | Passkey **public** verifier JSON |
| `SESSION_SECRET` | optional | yes (synced by CI when set) | HMAC for challenges + admin sessions |
| `R2_BUCKET` | — | `wrangler.toml` `[vars]` | Target bucket |
| `R2_PREFIX` | — | `wrangler.toml` `[vars]` | Scope (default `stickers/`) |
| `CREDENTIALS_TTL_SECONDS` | — | `wrangler.toml` `[vars]` | TTL (default `3600`) |
| `WEBAUTHN_RP_ID` | — | `wrangler.toml` `[vars]` | Default `zhongli.dev` |
| `WEBAUTHN_ORIGINS` | — | `wrangler.toml` `[vars]` | Allowed assertion origins |
| `AZURE_TRANSLATOR_KEY` | optional | yes (`wrangler secret put`) | Azure Translator F0 key |
| `AZURE_TRANSLATOR_REGION` | optional | yes (or `[vars]`) | Usually `global` |
| `GEMINI_API_KEY` | yes (for explain/finance AI) | yes (synced by CI when set) | Google AI Studio Gemini API key |

Never commit `.dev.vars` or real tokens.

**Azure Translator setup:** create F0 via CLI if the portal create blade fails (`az cognitiveservices account create … --kind TextTranslation --sku F0 --location global`), then:

```bash
npx wrangler secret put AZURE_TRANSLATOR_KEY
npx wrangler secret put AZURE_TRANSLATOR_REGION   # value: global
npx wrangler d1 migrations apply zhongli-languages --remote
```

**Gemini setup:** create a key at [Google AI Studio](https://aistudio.google.com/apikey), add GitHub Actions secret `GEMINI_API_KEY`, and redeploy (CI syncs the Worker secret). For local `wrangler dev`, put the same value in `.dev.vars`.

---

## 6. Register your passkey (one-time)

The private key never leaves your phone/browser. You only store the **public** verifier in GitHub/Worker secrets.

1. Open **`https://api.zhongli.dev/auth/register`** on a device that should hold the passkey (Safari/Chrome on your phone or Mac). Prefer an origin under `zhongli.dev` so `rpId` matches.
2. Tap **Create passkey**, complete the OS prompt, copy the JSON.
3. Add GitHub Actions secrets:
   - `WEBAUTHN_CREDENTIAL_JSON` = that JSON (single line is fine)
   - `SESSION_SECRET` = output of `openssl rand -base64 32`
4. Redeploy the Worker (push to `main` or `workflow_dispatch`) so CI syncs Worker secrets — or `npx wrangler secret put …` manually.
5. Visit `https://zhongli.dev/#/stickers`. If this browser has the passkey, the OS may prompt once; after success the upload control appears. Visitors without the passkey see no login UI and no upload button.
