//! Passkey-gated multilingual (zh/de/en/ja) vocabulary explain via Gemini + Azure.

use crate::languages::{self, WordRow};
use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsValue;
use worker::*;

/// Default multilingual flash-lite model for short zh/de/en/ja → DE/EN/JA vocab JSON.
const EXPLAIN_MODEL: &str = crate::gemini::DEFAULT_MODEL;
const EXPLAIN_MAX_CHARS: usize = 500;
/// Lexicon + alternatives + proposals JSON routinely exceeds ~640 tokens; 2k leaves headroom.
const EXPLAIN_MAX_TOKENS: u32 = 2048;

// Split across files for readability; include! keeps a single module namespace
// so private helpers stay shared without pub(super) churn.
include!("types.rs");
include!("models.rs");
include!("handler.rs");
include!("llm.rs");
include!("enrich.rs");
