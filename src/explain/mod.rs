//! Passkey-gated Chinese → multilingual vocabulary explain via Gemini + Azure.

use crate::languages::{self, WordRow};
use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;
use worker::*;

/// Default multilingual flash-lite model for short Chinese→DE/EN/JA vocab JSON.
const EXPLAIN_MODEL: &str = crate::gemini::DEFAULT_MODEL;
const EXPLAIN_MAX_CHARS: usize = 500;
/// Coach replies are small JSON; keep the cap tight to bound latency.
const EXPLAIN_MAX_TOKENS: u32 = 640;

// Split across files for readability; include! keeps a single module namespace
// so private helpers stay shared without pub(super) churn.
include!("types.rs");
include!("models.rs");
include!("handler.rs");
include!("llm.rs");
include!("enrich.rs");
