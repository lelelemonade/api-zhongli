#!/usr/bin/env node
/**
 * Backfill words.frequency_rank from HermitDave FrequencyWords lists.
 *
 * Prerequisites:
 *   - migration 0002 applied: npx wrangler d1 migrations apply zhongli-languages --remote
 *   - worker deployed with POST /languages/frequency
 *   - ADMIN session bearer in FREQUENCY_TOKEN (or pass --token)
 *
 * Usage:
 *   FREQUENCY_TOKEN=… node cloudflare/scripts/backfill-frequency.mjs [--lang de] [--api https://api.zhongli.dev]
 */
import { readFileSync, existsSync, writeFileSync, mkdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const cacheDir = join(__dirname, '.cache');

const args = process.argv.slice(2);
function flag(name, fallback) {
  const i = args.indexOf(`--${name}`);
  if (i >= 0 && args[i + 1]) return args[i + 1];
  return fallback;
}

const API = flag('api', process.env.LANGUAGES_API || 'https://api.zhongli.dev');
const LANG = flag('lang', 'de');
const TOKEN = flag('token', process.env.FREQUENCY_TOKEN || '');
const BATCH = Number(flag('batch', '60'));

if (!TOKEN) {
  console.error('Missing admin token. Set FREQUENCY_TOKEN or pass --token');
  process.exit(1);
}

const LIST_URLS = {
  de: 'https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/de/de_50k.txt',
  en: 'https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/en/en_50k.txt',
};

function normalizeLemmaSearch(lemma) {
  return lemma
    .trim()
    .toLowerCase()
    .replace(/\//g, '')
    .split(/\s+/)
    .join(' ');
}

async function loadFreqList(lang) {
  mkdirSync(cacheDir, { recursive: true });
  const cachePath = join(cacheDir, `${lang}_50k.txt`);
  if (!existsSync(cachePath)) {
    const url = LIST_URLS[lang];
    if (!url) throw new Error(`No frequency list for ${lang}`);
    console.log(`Downloading ${url}`);
    const res = await fetch(url);
    if (!res.ok) throw new Error(`Failed to download frequency list: ${res.status}`);
    writeFileSync(cachePath, await res.text());
  }
  const ranks = new Map();
  const text = readFileSync(cachePath, 'utf8');
  let i = 0;
  for (const line of text.split(/\n/)) {
    const word = line.trim().split(/\s+/)[0];
    if (!word) continue;
    i += 1;
    const key = word.toLowerCase();
    if (!ranks.has(key)) ranks.set(key, i);
  }
  return ranks;
}

async function fetchAllWords(lang) {
  const words = [];
  let cursor = null;
  for (;;) {
    const params = new URLSearchParams({ lang, limit: '200' });
    // Include both learned + unlearned by omitting learned filter.
    if (cursor) params.set('cursor', cursor);
    const res = await fetch(`${API}/languages/words?${params}`);
    if (!res.ok) throw new Error(`list words failed: ${res.status}`);
    const body = await res.json();
    words.push(...(body.words || []));
    cursor = body.next_cursor;
    if (!cursor) break;
  }
  return words;
}

async function postRanks(language, ranksObj) {
  const res = await fetch(`${API}/languages/frequency`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${TOKEN}`,
    },
    body: JSON.stringify({ language, ranks: ranksObj }),
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(body.error || `frequency update failed: ${res.status}`);
  return body;
}

const freq = await loadFreqList(LANG);
const words = await fetchAllWords(LANG);
console.log(`Loaded ${words.length} ${LANG} words; frequency list size ${freq.size}`);

const updates = new Map();
let exact = 0;
let fallback = 0;
for (const w of words) {
  const key = normalizeLemmaSearch(w.lemma);
  let rank = freq.get(key);
  if (rank != null) {
    exact += 1;
  } else if (w.lemma.includes('/')) {
    const base = normalizeLemmaSearch(w.lemma.split('/').slice(1).join('/'));
    rank = freq.get(base);
    if (rank != null) {
      // Prefer full form when present; base-only match gets a soft penalty.
      rank = rank + 50_000;
      fallback += 1;
    }
  }
  if (rank != null) updates.set(key, rank);
}

console.log(`Matched exact=${exact} fallback=${fallback} unmatched=${words.length - exact - fallback}`);

const entries = [...updates.entries()];
let updated = 0;
for (let i = 0; i < entries.length; i += BATCH) {
  const chunk = Object.fromEntries(entries.slice(i, i + BATCH));
  const result = await postRanks(LANG, chunk);
  updated += result.updated || 0;
  console.log(`Batch ${Math.floor(i / BATCH) + 1}: updated ${result.updated}`);
}
console.log(`Done. Rows touched≈${updated}`);
