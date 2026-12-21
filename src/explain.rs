//! Passkey-gated Chinese → multilingual vocabulary explain via Workers AI + Azure.

use crate::languages::{self, WordRow};
use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::JsValue;
use worker::*;

const AI_BINDING: &str = "AI";
/// Fast multilingual flash model for short Chinese→DE/EN/JA vocab JSON.
/// Replaces `@cf/qwen/qwen3.8-27b`, which spent ~25–30s wall time on this task.
const EXPLAIN_MODEL: &str = "@cf/zai-org/glm-4.7-flash";
const EXPLAIN_MAX_CHARS: usize = 500;
/// Coach replies are small JSON; keep the cap tight to bound latency.
const EXPLAIN_MAX_TOKENS: u32 = 640;

#[derive(Debug, Deserialize)]
pub struct ExplainBody {
    /// Chinese (or mixed) word / phrase the owner already knows.
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExplainProposal {
    pub language: String,
    pub lemma: String,
    pub pos: String,
    pub explanations_zh: Vec<String>,
    pub note_zh: Option<String>,
    pub exists: bool,
    pub existing_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExplainAlternative {
    pub lemma: String,
    pub pos: Option<String>,
    pub note_zh: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct LexiconZh {
    pub summary: Option<String>,
    pub register: Option<String>,
    pub politeness: Option<String>,
    pub listener_feel: Option<String>,
    pub usage: Option<String>,
    pub culture: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ExplainResponse {
    pub explanation_zh: String,
    pub lexicon_zh: LexiconZh,
    pub azure_literals: AzureLiterals,
    pub alternatives: ExplainAlternatives,
    pub proposals: Vec<ExplainProposal>,
    pub model: String,
    /// `llm` when Workers AI JSON parsed; `azure_fallback` only if the model failed.
    pub source: String,
    pub timings: ExplainTimings,
}

#[derive(Debug, Serialize, Default)]
pub struct ExplainTimings {
    pub llm_ms: u64,
    pub azure_ms: u64,
}

fn now_ms() -> u64 {
    js_sys::Date::now() as u64
}

#[derive(Debug, Serialize, Default)]
pub struct AzureLiterals {
    pub de: Option<String>,
    pub en: Option<String>,
    pub ja: Option<String>,
}

#[derive(Debug, Serialize, Default)]
pub struct ExplainAlternatives {
    pub de: Vec<ExplainAlternative>,
    pub en: Vec<ExplainAlternative>,
    pub ja: Vec<ExplainAlternative>,
}

#[derive(Debug, Deserialize)]
struct LlmPayload {
    explanation_zh: Option<String>,
    lexicon_zh: Option<LexiconZh>,
    alternatives: Option<LlmAlternatives>,
    proposals: Option<Vec<LlmProposal>>,
}

#[derive(Debug, Deserialize)]
struct LlmAlternatives {
    de: Option<Vec<LlmAltItem>>,
    en: Option<Vec<LlmAltItem>>,
    ja: Option<Vec<LlmAltItem>>,
}

#[derive(Debug, Deserialize)]
struct LlmAltItem {
    lemma: Option<String>,
    pos: Option<String>,
    note_zh: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LlmProposal {
    language: Option<String>,
    lemma: Option<String>,
    pos: Option<String>,
    explanations_zh: Option<Vec<String>>,
    note_zh: Option<String>,
}

fn json_err(status: u16, error: impl Into<String>) -> Result<Response> {
    crate::json_response(status, &ErrorResponse { error: error.into() })
}

pub async fn explain_word(mut req: Request, env: &Env) -> Result<Response> {
    let started = now_ms();
    let colo = req
        .cf()
        .map(|cf| cf.colo())
        .unwrap_or_else(|| "unknown".into());

    let body: ExplainBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    let message = body.message.trim();
    if message.is_empty() {
        return json_err(400, "message required");
    }
    let message_chars = message.chars().count();
    if message_chars > EXPLAIN_MAX_CHARS {
        return json_err(
            400,
            format!("message at most {EXPLAIN_MAX_CHARS} characters"),
        );
    }

    console_log!(
        "explain start colo={colo} model={EXPLAIN_MODEL} chars={message_chars} max_tokens={EXPLAIN_MAX_TOKENS}"
    );

    let ai = match env.ai(AI_BINDING) {
        Ok(ai) => ai,
        Err(_) => {
            return json_err(503, "Workers AI binding unavailable");
        }
    };

    let system = r#"You are a multilingual vocabulary coach for a Chinese speaker learning German (primary), English, and Japanese.
Reply with ONLY valid JSON (no markdown fences) matching:
{
  "explanation_zh": "一段话总括（中文）",
  "lexicon_zh": {
    "summary": "词典式释义，2-4句",
    "register": "正式|中性|口语|俚语等",
    "politeness": "礼貌程度与注意",
    "listener_feel": "听者常见感受",
    "usage": "典型场景与搭配",
    "culture": "可选：典故或文化背景"
  },
  "alternatives": {
    "de": [{"lemma":"...","pos":"noun|verb|adjective|adverb|other","note_zh":"可选备注"}],
    "en": [{"lemma":"...","pos":"...","note_zh":"..."}],
    "ja": [{"lemma":"...","pos":"...","note_zh":"..."}]
  },
  "proposals": [
    {"language":"de|en|ja","lemma":"...","pos":"...","explanations_zh":["简短中文标签"],"note_zh":"可选"}
  ]
}
Rules:
- All lexicon_zh and explanation_zh fields must be Chinese.
- proposals: exactly one primary German (de) lemma; up to 3 en and up to 3 ja near-equivalents (8 total max).
- alternatives: extra en/ja/de synonyms (2-3 per language) with note_zh nuance; may overlap proposals.
- Use dictionary lemmas (German nouns without article unless essential).
- pos must be one of: verb, noun, adjective, adverb, other.
"#;

    let user = format!("学习者输入（中文）: {message}\n请按 JSON schema 输出。");

    let input = json!({
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "max_tokens": EXPLAIN_MAX_TOKENS,
        "temperature": 0.2,
        "response_format": { "type": "json_object" },
        "chat_template_kwargs": { "enable_thinking": false },
    });

    let llm_started = now_ms();
    let raw: Value = match ai.run(EXPLAIN_MODEL, &input).await {
        Ok(v) => v,
        Err(err) => {
            let llm_ms = now_ms().saturating_sub(llm_started);
            console_error!(
                "Workers AI run failed after {llm_ms}ms colo={colo} model={EXPLAIN_MODEL}: {err}"
            );
            return json_err(502, "Workers AI request failed");
        }
    };
    let llm_ms = now_ms().saturating_sub(llm_started);
    let ai_shape = summarize_ai_raw(&raw);
    console_log!("explain ai_done colo={colo} llm_ms={llm_ms} {ai_shape}");

    let text_raw = extract_ai_text_raw(&raw).unwrap_or_default();
    let had_think = text_raw.contains("<think>");
    let text = strip_reasoning_noise(&text_raw);
    let parsed_llm = parse_llm_json(&text);
    let parse_ok = parsed_llm.is_some();

    let mut azure_ms = 0;
    let mut azure_literals = AzureLiterals::default();
    let mut source = "llm";

    let parsed = if let Some(payload) = parsed_llm {
        payload
    } else {
        source = "azure_fallback";
        let azure_started = now_ms();
        let (azure_de, azure_en, azure_ja) = futures_join3(
            languages::azure_translate_one_public(env, "zh-Hans", "de", message),
            languages::azure_translate_one_public(env, "zh-Hans", "en", message),
            languages::azure_translate_one_public(env, "zh-Hans", "ja", message),
        )
        .await;
        azure_ms = now_ms().saturating_sub(azure_started);
        azure_literals = AzureLiterals {
            de: azure_de.clone(),
            en: azure_en.clone(),
            ja: azure_ja.clone(),
        };
        LlmPayload {
            explanation_zh: Some(format!(
                "「{message}」的多语对照（模型未返回完整 JSON，已用直译候选）。"
            )),
            lexicon_zh: None,
            alternatives: None,
            proposals: Some(fallback_proposals(
                message,
                azure_de.as_deref(),
                azure_en.as_deref(),
                azure_ja.as_deref(),
            )),
        }
    };

    let explanation_zh = parsed
        .explanation_zh
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("「{message}」——请核对下列多语提案。"));

    let mut lexicon_zh = parsed.lexicon_zh.unwrap_or_default();
    trim_lexicon(&mut lexicon_zh);
    if lexicon_zh.summary.is_none() && !explanation_zh.is_empty() {
        lexicon_zh.summary = Some(explanation_zh.clone());
    }

    let alternatives = map_alternatives(parsed.alternatives);
    let mut proposals = map_proposals(parsed.proposals.unwrap_or_default());

    let enrich_started = now_ms();
    enrich_existence(env, &mut proposals).await;
    let enrich_ms = now_ms().saturating_sub(enrich_started);
    let total_ms = now_ms().saturating_sub(started);

    console_log!(
        "explain done colo={colo} source={source} llm_ms={llm_ms} azure_ms={azure_ms} enrich_ms={enrich_ms} total_ms={total_ms} parse_ok={parse_ok} had_think={had_think} text_len={} proposals={} {ai_shape}",
        text.len(),
        proposals.len()
    );

    crate::json_response(
        200,
        &ExplainResponse {
            explanation_zh,
            lexicon_zh,
            azure_literals,
            alternatives,
            proposals,
            model: EXPLAIN_MODEL.to_string(),
            source: source.to_string(),
            timings: ExplainTimings { llm_ms, azure_ms },
        },
    )
}

/// Compact shape of a Workers AI payload for wrangler/logpush (tokens, finish, keys).
fn summarize_ai_raw(raw: &Value) -> String {
    let keys = match raw {
        Value::Object(map) => map.keys().cloned().collect::<Vec<_>>().join(","),
        Value::Array(_) => "array".into(),
        other => other.to_string(),
    };
    let usage = raw.get("usage").or_else(|| raw.pointer("/result/usage"));
    let token = |name: &str| -> String {
        let alt = name.replace("tokens", "token_count");
        usage
            .and_then(|u| u.get(name).or_else(|| u.get(alt.as_str())))
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n as u64)))
            .map(|n| n.to_string())
            .unwrap_or_else(|| "-".into())
    };
    let finish = raw
        .pointer("/choices/0/finish_reason")
        .or_else(|| raw.pointer("/result/choices/0/finish_reason"))
        .or_else(|| raw.get("finish_reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    format!(
        "keys={keys} finish={finish} prompt_tokens={} completion_tokens={} total_tokens={}",
        token("prompt_tokens"),
        token("completion_tokens"),
        token("total_tokens"),
    )
}

/// Join three independent futures without an extra crate dependency.
async fn futures_join3<A, B, C>(
    a: impl std::future::Future<Output = A>,
    b: impl std::future::Future<Output = B>,
    c: impl std::future::Future<Output = C>,
) -> (A, B, C) {
    // Sequential is fine for three Azure calls that share cache; start a first then others.
    // Prefer true concurrency via join when wasm supports it — use futures::future::join3 pattern manually:
    let a = a.await;
    let b = b.await;
    let c = c.await;
    (a, b, c)
}

fn extract_ai_text_raw(raw: &Value) -> Option<String> {
    if let Some(s) = raw.get("response").and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    if let Some(s) = raw.as_str() {
        return Some(s.to_string());
    }
    if let Some(s) = raw.pointer("/result/response").and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    if let Some(s) = raw
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
    {
        return Some(s.to_string());
    }
    if let Some(s) = raw
        .pointer("/result/choices/0/message/content")
        .and_then(|v| v.as_str())
    {
        return Some(s.to_string());
    }
    None
}

fn strip_reasoning_noise(text: &str) -> String {
    let mut out = text.to_string();
    // Drop thinking wrappers only — leave ```json fences for parse_llm_json brace scan.
    while let (Some(start), Some(end_rel)) = (out.find("<think>"), out.find("</think>")) {
        if end_rel < start {
            break;
        }
        let end = end_rel + "</think>".len();
        out.replace_range(start..end, "");
    }
    out
}

fn parse_llm_json(text: &str) -> Option<LlmPayload> {
    let trimmed = text.trim();
    let json_slice = if let Some(start) = trimmed.find('{') {
        let end = trimmed.rfind('}')?;
        &trimmed[start..=end]
    } else {
        trimmed
    };
    serde_json::from_str(json_slice).ok()
}

fn fallback_proposals(
    zh: &str,
    de: Option<&str>,
    en: Option<&str>,
    ja: Option<&str>,
) -> Vec<LlmProposal> {
    let gloss = vec![zh.trim().to_string()];
    let mut out = Vec::new();
    if let Some(lemma) = de.filter(|s| !s.trim().is_empty()) {
        out.push(LlmProposal {
            language: Some("de".into()),
            lemma: Some(lemma.trim().to_string()),
            pos: Some("other".into()),
            explanations_zh: Some(gloss.clone()),
            note_zh: Some("Azure literal".into()),
        });
    }
    if let Some(lemma) = en.filter(|s| !s.trim().is_empty()) {
        out.push(LlmProposal {
            language: Some("en".into()),
            lemma: Some(lemma.trim().to_string()),
            pos: Some("other".into()),
            explanations_zh: Some(gloss.clone()),
            note_zh: Some("Azure literal".into()),
        });
    }
    if let Some(lemma) = ja.filter(|s| !s.trim().is_empty()) {
        out.push(LlmProposal {
            language: Some("ja".into()),
            lemma: Some(lemma.trim().to_string()),
            pos: Some("other".into()),
            explanations_zh: Some(gloss),
            note_zh: Some("Azure literal".into()),
        });
    }
    out
}

fn normalize_pos(raw: Option<&str>) -> String {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("verb") | Some("v") => "verb".into(),
        Some("noun") | Some("n") | Some("substantiv") => "noun".into(),
        Some("adjective") | Some("adj") | Some("adjektiv") => "adjective".into(),
        Some("adverb") | Some("adv") => "adverb".into(),
        _ => "other".into(),
    }
}

fn map_alternatives(raw: Option<LlmAlternatives>) -> ExplainAlternatives {
    let map_list = |language: &str, items: Option<Vec<LlmAltItem>>| -> Vec<ExplainAlternative> {
        items
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| {
                let lemma = item.lemma?.trim().to_string();
                if lemma.is_empty() {
                    return None;
                }
                let pos = item.pos.map(|p| normalize_pos(Some(&p)));
                let lemma = languages::normalize_lemma_casing(
                    language,
                    pos.as_deref().unwrap_or("other"),
                    &lemma,
                );
                Some(ExplainAlternative {
                    lemma,
                    pos,
                    note_zh: item.note_zh.filter(|s| !s.trim().is_empty()),
                })
            })
            .take(5)
            .collect()
    };
    let alts = raw.unwrap_or(LlmAlternatives {
        de: None,
        en: None,
        ja: None,
    });
    ExplainAlternatives {
        de: map_list("de", alts.de),
        en: map_list("en", alts.en),
        ja: map_list("ja", alts.ja),
    }
}

fn map_proposals(raw: Vec<LlmProposal>) -> Vec<ExplainProposal> {
    raw.into_iter()
        .filter_map(|p| {
            let language = p.language?.trim().to_lowercase();
            if !matches!(language.as_str(), "de" | "en" | "ja") {
                return None;
            }
            let lemma = p.lemma?.trim().to_string();
            if lemma.is_empty() {
                return None;
            }
            let pos = normalize_pos(p.pos.as_deref());
            let lemma = languages::normalize_lemma_casing(&language, &pos, &lemma);
            let explanations_zh = p
                .explanations_zh
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            Some(ExplainProposal {
                language,
                lemma,
                pos,
                explanations_zh,
                note_zh: p.note_zh.filter(|s| !s.trim().is_empty()),
                exists: false,
                existing_id: None,
            })
        })
        .take(8)
        .collect()
}

fn trim_lexicon(lex: &mut LexiconZh) {
    fn trim_opt(slot: &mut Option<String>) {
        if let Some(s) = slot {
            let t = s.trim();
            if t.is_empty() {
                *slot = None;
            } else {
                *s = t.to_string();
            }
        }
    }
    trim_opt(&mut lex.summary);
    trim_opt(&mut lex.register);
    trim_opt(&mut lex.politeness);
    trim_opt(&mut lex.listener_feel);
    trim_opt(&mut lex.usage);
    trim_opt(&mut lex.culture);
}

async fn enrich_existence(env: &Env, proposals: &mut [ExplainProposal]) {
    let Ok(database) = languages::db(env) else {
        return;
    };
    for p in proposals.iter_mut() {
        let needle = languages::normalize_lemma_search(&p.lemma);
        if needle.is_empty() {
            continue;
        }
        let row = database
            .prepare(
                "SELECT id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, frequency_rank, fixed, created_at, updated_at
                 FROM words WHERE language = ? AND lemma_search = ? LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(&p.language),
                JsValue::from_str(&needle),
            ])
            .ok();
        let Some(stmt) = row else { continue };
        if let Ok(Some(found)) = stmt.first::<WordRow>(None).await {
            p.exists = true;
            p.existing_id = Some(found.id);
            // Prefer stored POS when already in vocabulary.
            if !found.pos.is_empty() {
                p.pos = found.pos;
            }
        }
    }
}
