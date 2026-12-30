//! Passkey-gated free-tier usage snapshot (Azure + Cloudflare + Gemini).

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::JsValue;
use worker::*;

const BINDING: &str = "LanguagesDB";
const GRAPHQL_URL: &str = "https://api.cloudflare.com/client/v4/graphql";

const AZURE_TRANSLATOR_CHARS_MONTH: u64 = 2_000_000;
const WORKERS_REQUESTS_DAY: u64 = 100_000;
const R2_STORAGE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const R2_CLASS_A_MONTH: u64 = 1_000_000;
const R2_CLASS_B_MONTH: u64 = 10_000_000;
/// Workers Free D1 daily caps (reset 00:00 UTC).
const D1_ROWS_READ_DAY: u64 = 5_000_000;
const D1_ROWS_WRITTEN_DAY: u64 = 100_000;
/// `zhongli-languages` — keep in sync with wrangler.toml `database_id`.
const D1_DATABASE_ID: &str = "f04fba32-cf32-4bb1-b78d-be3724cd3c35";

const METER_AZURE_TRANSLATOR_CHARS: &str = "azure_translator_chars";
const METER_GEMINI_RPD_PREFIX: &str = "gemini_rpd:";
const METER_GEMINI_RPM_PREFIX: &str = "gemini_rpm:";
const METER_GEMINI_TPM_PREFIX: &str = "gemini_tpm:";

// Split across files for readability; include! keeps a single module namespace
// so private helpers stay shared without pub(super) churn.
include!("types.rs");
include!("meters.rs");
include!("cloudflare.rs");
include!("handler.rs");
include!("cron_precheck.rs");
