//! Passkey-gated personal finance API (bank statements on D1 + PDFs on R2).

use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::JsValue;
use worker::*;

use crate::auth;
use crate::credentials;

const BINDING: &str = "LanguagesDB";
const DEFAULT_FINANCE_PREFIX: &str = "finance/";
/// Cheap Flash-Lite for payee → category labels.
const CLASSIFY_MODEL: &str = crate::gemini::DEFAULT_MODEL;
const CLASSIFY_BATCH: usize = 40;
const CLASSIFY_MAX_TOKENS: u32 = 1024;
const CLASSIFY_DEFAULT_LIMIT: usize = 300;
const CLASSIFY_MAX_LIMIT: usize = 1000;

// Split across files for readability; include! keeps a single module namespace
// so private helpers stay shared without pub(super) churn.
include!("types.rs");
include!("util.rs");
include!("router.rs");
include!("import.rs");
include!("helpers.rs");
include!("statements.rs");
include!("overview.rs");
include!("classify.rs");
include!("tests_scrub.rs");
