//! Languages vocabulary API backed by D1.

use crate::auth;
use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use wasm_bindgen::JsValue;
use worker::*;

const BINDING: &str = "LanguagesDB";
const LANGUAGES_CACHE_KV: &str = "LANGUAGES_CACHE";
const STATS_KV_KEY: &str = "languages:stats:v1";
const STATS_KV_TTL_SECS: u64 = 86_400;
const AZURE_TRANSLATE_URL: &str =
    "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0";
const TRANSLATE_MAX_ITEMS: usize = 20;
const TRANSLATE_MAX_CHARS: usize = 2000;

/// Enrichment schema version. Cron / fix re-runs any row with `version <` this.
/// Bump when fix_word rules change (senses, forms, POS mapping, etc.).
const WORD_ENRICH_TARGET_VERSION: i64 = 2;

// Split across files for readability; include! keeps a single module namespace
// so private helpers stay shared without pub(super) churn.
include!("types.rs");
include!("util.rs");
include!("fts.rs");
include!("router.rs");
include!("words_read.rs");
include!("words_write.rs");
include!("import.rs");
include!("wiktionary.rs");
include!("translate.rs");
include!("audit.rs");
include!("propose.rs");
include!("fix_schedule.rs");
include!("fix_wiki.rs");
include!("fix_word.rs");
include!("tests_lemma_casing.rs");
