//! Google Gemini Developer API (AI Studio key) for explain + finance classify.

use serde::{Deserialize, Serialize};
use serde_json::json;
use worker::*;

const GEMINI_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
/// Default for vocab coach + finance classify (free-tier Flash-Lite).
pub const DEFAULT_MODEL: &str = "gemini-3.5-flash-lite";

#[derive(Debug, Clone, Copy)]
pub struct FreeTierLimits {
    pub rpm: u64,
    pub tpm: u64,
    pub rpd: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GeminiModelInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub rpm_limit: u64,
    pub tpm_limit: u64,
    pub rpd_limit: u64,
}

/// Curated free-tier text models (AI Studio Rate Limit table, Free tier).
const CATALOG: &[(&str, &str, &str, FreeTierLimits)] = &[
    (
        "gemini-3.5-flash-lite",
        "Gemini 3.5 Flash-Lite",
        "Fast free-tier Flash-Lite for high-throughput JSON tasks.",
        FreeTierLimits {
            rpm: 15,
            tpm: 250_000,
            rpd: 500,
        },
    ),
    (
        "gemini-3.1-flash-lite",
        "Gemini 3.1 Flash-Lite",
        "Previous Flash-Lite generation; same free RPM/TPM/RPD class.",
        FreeTierLimits {
            rpm: 15,
            tpm: 250_000,
            rpd: 500,
        },
    ),
    (
        "gemini-helium",
        "Gemini Helium",
        "Fast high-volume Gemini 4-class model (tight free RPD).",
        FreeTierLimits {
            rpm: 5,
            tpm: 250_000,
            rpd: 20,
        },
    ),
    (
        "gemini-4-hydrogen",
        "Gemini 4 Hydrogen",
        "Gemini 4 free-tier text model (tight free RPD).",
        FreeTierLimits {
            rpm: 5,
            tpm: 250_000,
            rpd: 20,
        },
    ),
    (
        "gemini-3.8-flash",
        "Gemini 3.8 Flash",
        "Previous-generation Flash for agentic / structured tasks.",
        FreeTierLimits {
            rpm: 5,
            tpm: 250_000,
            rpd: 20,
        },
    ),
    (
        "gemini-3.6-flash",
        "Gemini 3.6 Flash",
        "Previous-generation Flash; balanced speed.",
        FreeTierLimits {
            rpm: 5,
            tpm: 250_000,
            rpd: 20,
        },
    ),
];

#[derive(Debug)]
pub struct GeminiUsage {
    pub prompt_tokens: u64,
    pub candidates_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Debug)]
pub struct GeminiGenerateResult {
    pub text: String,
    pub usage: GeminiUsage,
}

#[derive(Debug, Deserialize)]
struct GenerateContentResponse {
    candidates: Option<Vec<Candidate>>,
    #[serde(rename = "usageMetadata")]
    usage_metadata: Option<UsageMetadata>,
    error: Option<GeminiApiError>,
}

#[derive(Debug, Deserialize)]
struct Candidate {
    content: Option<Content>,
}

#[derive(Debug, Deserialize)]
struct Content {
    parts: Option<Vec<Part>>,
}

#[derive(Debug, Deserialize)]
struct Part {
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UsageMetadata {
    #[serde(rename = "promptTokenCount")]
    prompt_token_count: Option<u64>,
    #[serde(rename = "candidatesTokenCount")]
    candidates_token_count: Option<u64>,
    #[serde(rename = "totalTokenCount")]
    total_token_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GeminiApiError {
    message: Option<String>,
    status: Option<String>,
}

pub fn catalog_models() -> Vec<GeminiModelInfo> {
    CATALOG
        .iter()
        .map(|(id, name, desc, lim)| GeminiModelInfo {
            id: (*id).to_string(),
            name: (*name).to_string(),
            description: Some((*desc).to_string()),
            rpm_limit: lim.rpm,
            tpm_limit: lim.tpm,
            rpd_limit: lim.rpd,
        })
        .collect()
}

pub fn free_tier_limits(model: &str) -> Option<FreeTierLimits> {
    CATALOG
        .iter()
        .find(|(id, ..)| *id == model)
        .map(|(_, _, _, lim)| *lim)
}

pub fn is_allowed_model(model: &str) -> bool {
    free_tier_limits(model).is_some()
}

pub fn resolve_model(requested: Option<&str>) -> std::result::Result<String, String> {
    let raw = requested.map(str::trim).filter(|s| !s.is_empty());
    let model = raw.unwrap_or(DEFAULT_MODEL);
    if !is_allowed_model(model) {
        return Err(format!(
            "model must be a known Gemini id (default {DEFAULT_MODEL})"
        ));
    }
    Ok(model.to_string())
}

fn api_key(env: &Env) -> std::result::Result<String, String> {
    env.secret("GEMINI_API_KEY")
        .map(|v| v.to_string())
        .map_err(|_| "GEMINI_API_KEY secret not configured".to_string())
}

/// Chat-style generateContent with optional system instruction + JSON mime type.
pub async fn generate_json(
    env: &Env,
    model: &str,
    system: &str,
    user: &str,
    max_output_tokens: u32,
    temperature: f64,
) -> std::result::Result<GeminiGenerateResult, String> {
    let key = api_key(env)?;
    let url = format!("{GEMINI_BASE}/models/{model}:generateContent");

    let body = json!({
        "system_instruction": {
            "parts": [{ "text": system }]
        },
        "contents": [{
            "role": "user",
            "parts": [{ "text": user }]
        }],
        "generationConfig": {
            "temperature": temperature,
            "maxOutputTokens": max_output_tokens,
            "responseMimeType": "application/json"
        }
    });

    let headers = Headers::new();
    headers
        .set("Content-Type", "application/json")
        .map_err(|e| e.to_string())?;
    headers
        .set("x-goog-api-key", &key)
        .map_err(|e| e.to_string())?;
    headers
        .set("Accept", "application/json")
        .map_err(|e| e.to_string())?;

    let request = Request::new_with_init(
        &url,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(wasm_bindgen::JsValue::from_str(
                &serde_json::to_string(&body).map_err(|e| e.to_string())?,
            ))),
    )
    .map_err(|e| e.to_string())?;

    let mut resp = Fetch::Request(request)
        .send()
        .await
        .map_err(|e| format!("Gemini fetch failed: {e}"))?;
    let status = resp.status_code();
    let parsed: GenerateContentResponse = resp
        .json()
        .await
        .map_err(|e| format!("Gemini response JSON: {e}"))?;

    if let Some(err) = parsed.error {
        let msg = err.message.unwrap_or_else(|| "unknown error".into());
        let st = err.status.unwrap_or_default();
        return Err(format!("Gemini API error HTTP {status} {st}: {msg}"));
    }
    if status < 200 || status >= 300 {
        return Err(format!("Gemini HTTP {status}"));
    }

    let text = parsed
        .candidates
        .as_ref()
        .and_then(|c| c.first())
        .and_then(|c| c.content.as_ref())
        .and_then(|c| c.parts.as_ref())
        .and_then(|parts| {
            parts.iter().find_map(|p| {
                p.text
                    .as_ref()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            })
        })
        .ok_or_else(|| "Gemini returned empty candidates".to_string())?;

    let meta = parsed.usage_metadata.unwrap_or(UsageMetadata {
        prompt_token_count: None,
        candidates_token_count: None,
        total_token_count: None,
    });
    let prompt_tokens = meta.prompt_token_count.unwrap_or(0);
    let candidates_tokens = meta.candidates_token_count.unwrap_or(0);
    let total_tokens = meta
        .total_token_count
        .unwrap_or(prompt_tokens.saturating_add(candidates_tokens));

    Ok(GeminiGenerateResult {
        text,
        usage: GeminiUsage {
            prompt_tokens,
            candidates_tokens,
            total_tokens,
        },
    })
}

/// Compact log line for wrangler / logpush.
pub fn summarize_usage(usage: &GeminiUsage) -> String {
    format!(
        "prompt_tokens={} candidates_tokens={} total_tokens={}",
        usage.prompt_tokens, usage.candidates_tokens, usage.total_tokens
    )
}
