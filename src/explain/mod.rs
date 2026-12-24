//! Passkey-gated Chinese → multilingual vocabulary explain via Workers AI + Azure.

use crate::languages::{self, WordRow};
use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::JsValue;
use worker::*;

const AI_BINDING: &str = "AI";
/// Default multilingual flash model for short Chinese→DE/EN/JA vocab JSON.
/// Replaces `@cf/qwen/qwen3.8-27b`, which spent ~25–30s wall time on this task.
const EXPLAIN_MODEL: &str = "@cf/zai-org/glm-4.7-flash";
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
