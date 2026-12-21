//! Languages vocabulary API backed by D1.

use crate::auth;
use crate::shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use wasm_bindgen::JsValue;
use worker::*;

const BINDING: &str = "LanguagesDB";
const AZURE_TRANSLATE_URL: &str =
    "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0";
const TRANSLATE_MAX_ITEMS: usize = 20;
const TRANSLATE_MAX_CHARS: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordRow {
    pub id: String,
    pub language: String,
    pub lemma: String,
    pub lemma_search: String,
    pub pos: String,
    pub learned: i64,
    pub explanations_zh: String,
    pub metadata: String,
    pub frequency_rank: Option<i64>,
    /// 1 when the enrichment pipeline finished (cron / fix / create).
    #[serde(default)]
    pub fixed: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordOut {
    pub id: String,
    pub language: String,
    pub lemma: String,
    pub pos: String,
    pub learned: bool,
    pub explanations_zh: Vec<String>,
    pub metadata: Value,
    /// 1 = most common in corpus; null when unknown.
    pub frequency_rank: Option<i64>,
    /// True after admin reviewed/approved audit proposals.
    pub fixed: bool,
    pub created_at: i64,
    pub updated_at: i64,
    /// When list search hit an alternate surface, the matching form (not the lemma).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_form: Option<FormOut>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedWord {
    pub id: String,
    pub language: String,
    pub lemma: String,
    pub pos: String,
    pub learned: bool,
    pub direction: String,
    #[serde(default)]
    pub link_metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenseExampleOut {
    pub id: String,
    pub sentence: String,
    pub translation_zh: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenseOut {
    pub id: String,
    pub glosses_zh: Vec<String>,
    pub notes: String,
    pub examples: Vec<SenseExampleOut>,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormOut {
    pub id: String,
    pub surface: String,
    pub label: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordDetail {
    #[serde(flatten)]
    pub word: WordOut,
    pub links: Vec<LinkedWord>,
    #[serde(default)]
    pub senses: Vec<SenseOut>,
    #[serde(default)]
    pub forms: Vec<FormOut>,
}

#[derive(Debug, Deserialize)]
pub struct SenseExampleIn {
    pub sentence: String,
    #[serde(default)]
    pub translation_zh: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SenseIn {
    pub glosses_zh: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub examples: Option<Vec<SenseExampleIn>>,
}

#[derive(Debug, Deserialize)]
pub struct FormIn {
    pub surface: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PutSensesBody {
    pub senses: Vec<SenseIn>,
}

#[derive(Debug, Deserialize)]
pub struct PutFormsBody {
    pub forms: Vec<FormIn>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWordBody {
    pub language: String,
    pub lemma: String,
    pub pos: Option<String>,
    pub learned: Option<bool>,
    pub explanations_zh: Option<Vec<String>>,
    pub metadata: Option<Value>,
    /// 1 = most common. Omitted when unknown.
    #[serde(default)]
    pub frequency_rank: Option<i64>,
    /// Optional: create translation links to these existing word IDs.
    pub link_to: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct PatchWordBody {
    pub lemma: Option<String>,
    pub pos: Option<String>,
    pub learned: Option<bool>,
    pub explanations_zh: Option<Vec<String>>,
    pub metadata: Option<Value>,
    pub frequency_rank: Option<i64>,
    pub fixed: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct FrequencyBody {
    /// Language code (de / en / ja). Required.
    pub language: String,
    /// Map of lemma_search → rank (1 = most common).
    pub ranks: std::collections::HashMap<String, i64>,
}

#[derive(Debug, Deserialize)]
pub struct LinkBody {
    pub from_word_id: String,
    pub to_word_id: String,
    pub relation: Option<String>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct ImportBody {
    /// verb | noun | adjective | adverb
    pub pos: String,
    /// Raw CSV text (header row required).
    pub csv: String,
}

#[derive(Debug, Deserialize)]
pub struct TranslateBody {
    /// Plain-text strings to translate (HTML should be stripped by the client).
    pub texts: Vec<String>,
    /// BCP-47 / Azure source code (e.g. en, de). Optional → auto-detect.
    pub from: Option<String>,
    /// Target language. Defaults to Simplified Chinese.
    pub to: Option<String>,
}

pub(crate) fn db(env: &Env) -> Result<D1Database> {
    env.d1(BINDING)
}

fn now_secs() -> i64 {
    js_sys::Date::now() as i64 / 1000
}

fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 10];
    let _ = getrandom::fill(&mut bytes);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{hex}")
}

pub fn normalize_lemma_search(lemma: &str) -> String {
    lemma
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| *c != '/')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Dictionary display casing: only German nouns are capitalized.
/// English / Japanese / DE non-nouns are lowercased (Japanese scripts are unchanged).
pub fn normalize_lemma_casing(language: &str, pos: &str, lemma: &str) -> String {
    let trimmed = lemma.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if language == "ja" {
        return trimmed.to_string();
    }
    let lower: String = trimmed
        .chars()
        .flat_map(|c| c.to_lowercase())
        .collect();
    if language == "de" && pos == "noun" {
        capitalize_first_letter(&lower)
    } else {
        lower
    }
}

fn capitalize_first_letter(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = false;
    for c in s.chars() {
        if !done && c.is_alphabetic() {
            for u in c.to_uppercase() {
                out.push(u);
            }
            done = true;
        } else {
            out.push(c);
        }
    }
    out
}

fn split_slash_parts(raw: &str) -> Vec<String> {
    raw.split('/')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_boolish(raw: &str) -> bool {
    matches!(
        raw.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "y" | "x" | "✓" | "checked"
    )
}

fn word_out(row: &WordRow) -> WordOut {
    let explanations_zh: Vec<String> =
        serde_json::from_str(&row.explanations_zh).unwrap_or_default();
    let metadata: Value = serde_json::from_str(&row.metadata).unwrap_or(json!({}));
    WordOut {
        id: row.id.clone(),
        language: row.language.clone(),
        lemma: normalize_lemma_casing(&row.language, &row.pos, &row.lemma),
        pos: row.pos.clone(),
        learned: row.learned != 0,
        explanations_zh,
        metadata,
        frequency_rank: row.frequency_rank,
        fixed: row.fixed != 0,
        created_at: row.created_at,
        updated_at: row.updated_at,
        matched_form: None,
    }
}

const WORD_SELECT: &str = "SELECT id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, frequency_rank, fixed, created_at, updated_at FROM words";

fn require_admin(env: &Env, req: &Request) -> std::result::Result<(), (u16, String)> {
    let authorization = req.headers().get("Authorization").ok().flatten();
    auth::validate_session_token(env, authorization.as_deref()).map_err(|e| (401, e))
}

fn json_err(status: u16, error: impl Into<String>) -> Result<Response> {
    crate::json_response(
        status,
        &ErrorResponse {
            error: error.into(),
        },
    )
}

pub async fn handle(req: Request, env: Env, path: &str, method: Method) -> Result<Response> {
    let path = path.trim_end_matches('/');

    // CORS preflight handled by caller for /languages*

    if path == "/languages/stats" && method == Method::Get {
        return stats(&env).await;
    }

    if path == "/languages/words" && method == Method::Get {
        return list_words(&req, &env).await;
    }

    if path == "/languages/words" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return create_word(req, &env).await;
    }

    if path == "/languages/words/propose" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return propose_word(req, &env).await;
    }

    if path == "/languages/import" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return import_csv(req, &env).await;
    }

    if path == "/languages/frequency" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return apply_frequency_ranks(req, &env).await;
    }

    if path == "/languages/links" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return create_link(req, &env).await;
    }

    if path == "/languages/links" && method == Method::Delete {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return delete_link(req, &env).await;
    }

    if path == "/languages/wiktionary" && method == Method::Get {
        return wiktionary_proxy(&req, &env).await;
    }

    if path == "/languages/translate" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return translate_texts(req, &env).await;
    }

    if path == "/languages/explain" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return crate::explain::explain_word(req, &env).await;
    }

    if let Some(rest) = path.strip_prefix("/languages/words/") {
        if let Some(id) = rest.strip_suffix("/audit") {
            if !id.is_empty() && !id.contains('/') && method == Method::Get {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return audit_word(&env, id).await;
            }
        }
        if let Some(id) = rest.strip_suffix("/fix") {
            if !id.is_empty() && !id.contains('/') && method == Method::Post {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return fix_word_route(&env, id).await;
            }
        }
        if let Some(id) = rest.strip_suffix("/senses") {
            if !id.is_empty() && !id.contains('/') && method == Method::Put {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return put_word_senses(req, &env, id).await;
            }
        }
        if let Some(id) = rest.strip_suffix("/forms") {
            if !id.is_empty() && !id.contains('/') && method == Method::Put {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return put_word_forms(req, &env, id).await;
            }
        }
        if !rest.is_empty() && !rest.contains('/') {
            match method {
                Method::Get => return get_word(&env, rest).await,
                Method::Patch => {
                    if let Err((code, err)) = require_admin(&env, &req) {
                        return json_err(code, err);
                    }
                    return patch_word(req, &env, rest).await;
                }
                _ => {}
            }
        }
    }

    json_err(404, format!("not found: {method:?} {path}"))
}

async fn stats(env: &Env) -> Result<Response> {
    let database = db(env)?;
    let rows = database
        .prepare(
            "SELECT language, pos, COUNT(*) as total, SUM(learned) as learned
             FROM words GROUP BY language, pos",
        )
        .all()
        .await?
        .results::<StatsRow>()?;

    let mut by_language: Value = json!({});
    for row in rows {
        let lang = row.language;
        let entry = by_language
            .as_object_mut()
            .unwrap()
            .entry(lang.clone())
            .or_insert_with(|| json!({ "total": 0, "learned": 0, "by_pos": {} }));
        let total = entry["total"].as_i64().unwrap_or(0) + row.total;
        let learned = entry["learned"].as_i64().unwrap_or(0) + row.learned.unwrap_or(0);
        entry["total"] = json!(total);
        entry["learned"] = json!(learned);
        let pos_key = row.pos.unwrap_or_else(|| "other".to_string());
        entry["by_pos"][pos_key] = json!({
            "total": row.total,
            "learned": row.learned.unwrap_or(0),
        });
    }

    crate::json_response(
        200,
        &json!({
            "languages": by_language,
        }),
    )
}

#[derive(Deserialize)]
struct StatsRow {
    language: String,
    pos: Option<String>,
    total: i64,
    learned: Option<i64>,
}

async fn list_words(req: &Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let lang = url
        .query_pairs()
        .find(|(k, _)| k == "lang")
        .map(|(_, v)| v.to_string());
    let q = url
        .query_pairs()
        .find(|(k, _)| k == "q")
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    let pos = url
        .query_pairs()
        .find(|(k, _)| k == "pos")
        .map(|(_, v)| v.to_string());
    let learned = url
        .query_pairs()
        .find(|(k, _)| k == "learned")
        .and_then(|(_, v)| match v.as_ref() {
            "1" | "true" => Some(1i64),
            "0" | "false" => Some(0i64),
            _ => None,
        });
    let sort = url
        .query_pairs()
        .find(|(k, _)| k == "sort")
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| "frequency".into());
    let sort = match sort.as_str() {
        "newest" | "oldest" | "frequency" => sort,
        _ => "frequency".into(),
    };
    let limit: i64 = url
        .query_pairs()
        .find(|(k, _)| k == "limit")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let cursor = url
        .query_pairs()
        .find(|(k, _)| k == "cursor")
        .map(|(_, v)| v.to_string());

    let mut sql = format!("{WORD_SELECT} WHERE 1=1");
    let mut binds: Vec<JsValue> = Vec::new();

    if let Some(lang) = &lang {
        sql.push_str(" AND language = ?");
        binds.push(JsValue::from_str(lang));
    }
    if let Some(pos) = &pos {
        sql.push_str(" AND pos = ?");
        binds.push(JsValue::from_str(pos));
    }
    if let Some(learned) = learned {
        sql.push_str(" AND learned = ?");
        binds.push(JsValue::from_f64(learned as f64));
    }
    if !q.trim().is_empty() {
        let needle = format!("%{}%", normalize_lemma_search(&q));
        let gloss_needle = format!("%{}%", q.trim());
        sql.push_str(
            " AND (
                lemma_search LIKE ?
                OR explanations_zh LIKE ?
                OR EXISTS (
                  SELECT 1 FROM word_forms f
                  WHERE f.word_id = words.id AND f.surface_search LIKE ?
                )
                OR EXISTS (
                  SELECT 1 FROM word_senses s
                  WHERE s.word_id = words.id AND s.glosses_zh LIKE ?
                )
              )",
        );
        binds.push(JsValue::from_str(&needle));
        binds.push(JsValue::from_str(&gloss_needle));
        binds.push(JsValue::from_str(&needle));
        binds.push(JsValue::from_str(&gloss_needle));
    }

    match sort.as_str() {
        "newest" => {
            // Cursor: "newest|{created_at}|{id}"
            if let Some(cursor) = &cursor {
                let parts: Vec<&str> = cursor.splitn(3, '|').collect();
                if parts.len() == 3 && parts[0] == "newest" {
                    if let Ok(created) = parts[1].parse::<i64>() {
                        sql.push_str(
                            " AND (created_at < ? OR (created_at = ? AND id < ?))",
                        );
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_str(parts[2]));
                    }
                }
            }
            sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
        }
        "oldest" => {
            // Cursor: "oldest|{created_at}|{id}"
            if let Some(cursor) = &cursor {
                let parts: Vec<&str> = cursor.splitn(3, '|').collect();
                if parts.len() == 3 && parts[0] == "oldest" {
                    if let Ok(created) = parts[1].parse::<i64>() {
                        sql.push_str(
                            " AND (created_at > ? OR (created_at = ? AND id > ?))",
                        );
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_str(parts[2]));
                    }
                }
            }
            sql.push_str(" ORDER BY created_at ASC, id ASC LIMIT ?");
        }
        _ => {
            // Frequency (default). Cursor: "{rank}|{lemma_search}|{id}"
            if let Some(cursor) = &cursor {
                let parts: Vec<&str> = cursor.split('|').collect();
                if parts.len() == 3 && parts[0] != "newest" && parts[0] != "oldest" {
                    let rank_raw = parts[0];
                    let lemma_c = parts[1];
                    let id_c = parts[2];
                    if rank_raw.is_empty() {
                        sql.push_str(
                            " AND frequency_rank IS NULL AND (lemma_search > ? OR (lemma_search = ? AND id > ?))",
                        );
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(id_c));
                    } else if let Ok(rank) = rank_raw.parse::<i64>() {
                        sql.push_str(
                            " AND (
                                (frequency_rank IS NOT NULL AND frequency_rank > ?)
                                OR (frequency_rank IS NOT NULL AND frequency_rank = ? AND (lemma_search > ? OR (lemma_search = ? AND id > ?)))
                                OR frequency_rank IS NULL
                              )",
                        );
                        binds.push(JsValue::from_f64(rank as f64));
                        binds.push(JsValue::from_f64(rank as f64));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(id_c));
                    }
                } else if parts.len() == 1 {
                    // Legacy id-only cursor.
                    sql.push_str(" AND id > ?");
                    binds.push(JsValue::from_str(cursor));
                }
            }
            sql.push_str(
                " ORDER BY (frequency_rank IS NULL) ASC, frequency_rank ASC, lemma_search ASC, id ASC LIMIT ?",
            );
        }
    }
    binds.push(JsValue::from_f64(limit as f64));

    let database = db(env)?;
    let stmt = database.prepare(&sql).bind(&binds)?;
    let rows = stmt.all().await?.results::<WordRow>()?;
    let mut words: Vec<WordOut> = rows.iter().map(word_out).collect();
    if !q.trim().is_empty() {
        attach_matched_forms(&database, &mut words, &q).await?;
    }
    let next_cursor = if words.len() as i64 == limit {
        rows.last().map(|r| match sort.as_str() {
            "newest" => format!("newest|{}|{}", r.created_at, r.id),
            "oldest" => format!("oldest|{}|{}", r.created_at, r.id),
            _ => {
                let rank = r.frequency_rank.map(|n| n.to_string()).unwrap_or_default();
                format!("{rank}|{}|{}", r.lemma_search, r.id)
            }
        })
    } else {
        None
    };

    crate::json_response(
        200,
        &json!({
            "words": words,
            "next_cursor": next_cursor,
            "sort": sort,
        }),
    )
}

async fn get_word(env: &Env, id: &str) -> Result<Response> {
    let database = db(env)?;
    let row = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(id)])?
        .first::<WordRow>(None)
        .await?;

    let Some(row) = row else {
        return json_err(404, "word not found");
    };

    let links = load_links(&database, id).await?;
    let senses = load_senses(&database, id).await?;
    let forms = load_forms(&database, id).await?;
    crate::json_response(
        200,
        &WordDetail {
            word: word_out(&row),
            links,
            senses,
            forms,
        },
    )
}

async fn load_senses(database: &D1Database, word_id: &str) -> Result<Vec<SenseOut>> {
    #[derive(Deserialize)]
    struct SenseRow {
        id: String,
        glosses_zh: String,
        notes: String,
        sort_order: i64,
    }
    #[derive(Deserialize)]
    struct ExampleRow {
        id: String,
        sense_id: String,
        sentence: String,
        translation_zh: String,
        sort_order: i64,
    }

    let sense_rows = database
        .prepare(
            "SELECT id, glosses_zh, notes, sort_order FROM word_senses
             WHERE word_id = ? ORDER BY sort_order ASC, id ASC",
        )
        .bind(&[JsValue::from_str(word_id)])?
        .all()
        .await?
        .results::<SenseRow>()?;

    if sense_rows.is_empty() {
        return Ok(Vec::new());
    }

    let example_rows = database
        .prepare(
            "SELECT e.id, e.sense_id, e.sentence, e.translation_zh, e.sort_order
             FROM word_sense_examples e
             JOIN word_senses s ON s.id = e.sense_id
             WHERE s.word_id = ?
             ORDER BY e.sort_order ASC, e.id ASC",
        )
        .bind(&[JsValue::from_str(word_id)])?
        .all()
        .await?
        .results::<ExampleRow>()?;

    let mut examples_by_sense: std::collections::HashMap<String, Vec<SenseExampleOut>> =
        std::collections::HashMap::new();
    for ex in example_rows {
        examples_by_sense
            .entry(ex.sense_id)
            .or_default()
            .push(SenseExampleOut {
                id: ex.id,
                sentence: ex.sentence,
                translation_zh: ex.translation_zh,
                sort_order: ex.sort_order,
            });
    }

    Ok(sense_rows
        .into_iter()
        .map(|s| SenseOut {
            id: s.id.clone(),
            glosses_zh: serde_json::from_str(&s.glosses_zh).unwrap_or_default(),
            notes: s.notes,
            examples: examples_by_sense.remove(&s.id).unwrap_or_default(),
            sort_order: s.sort_order,
        })
        .collect())
}

async fn load_forms(database: &D1Database, word_id: &str) -> Result<Vec<FormOut>> {
    #[derive(Deserialize)]
    struct FormRow {
        id: String,
        surface: String,
        label: String,
        sort_order: i64,
    }

    let rows = database
        .prepare(
            "SELECT id, surface, label, sort_order FROM word_forms
             WHERE word_id = ? ORDER BY sort_order ASC, id ASC",
        )
        .bind(&[JsValue::from_str(word_id)])?
        .all()
        .await?
        .results::<FormRow>()?;

    Ok(rows
        .into_iter()
        .map(|r| FormOut {
            id: r.id,
            surface: r.surface,
            label: r.label,
            sort_order: r.sort_order,
        })
        .collect())
}

/// When list `q` matches a form surface (not the lemma), attach that form for UI.
async fn attach_matched_forms(
    database: &D1Database,
    words: &mut [WordOut],
    q: &str,
) -> Result<()> {
    let needle = normalize_lemma_search(q);
    if needle.is_empty() || words.is_empty() {
        return Ok(());
    }
    let like = format!("%{needle}%");

    #[derive(Deserialize)]
    struct FormHit {
        word_id: String,
        id: String,
        surface: String,
        label: String,
        sort_order: i64,
    }

    let mut by_word: std::collections::HashMap<String, FormOut> =
        std::collections::HashMap::new();
    for word in words.iter() {
        if normalize_lemma_search(&word.lemma).contains(&needle) {
            continue;
        }
        let rows = database
            .prepare(
                "SELECT word_id, id, surface, label, sort_order FROM word_forms
                 WHERE word_id = ? AND surface_search LIKE ?
                 ORDER BY sort_order ASC, id ASC LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(&word.id),
                JsValue::from_str(&like),
            ])?
            .all()
            .await?
            .results::<FormHit>()?;
        if let Some(hit) = rows.into_iter().next() {
            by_word.insert(
                hit.word_id,
                FormOut {
                    id: hit.id,
                    surface: hit.surface,
                    label: hit.label,
                    sort_order: hit.sort_order,
                },
            );
        }
    }

    for word in words.iter_mut() {
        if let Some(form) = by_word.remove(&word.id) {
            word.matched_form = Some(form);
        }
    }
    Ok(())
}

async fn upsert_word_form(
    database: &D1Database,
    word_id: &str,
    surface: &str,
    label: &str,
) -> Result<()> {
    let surface = surface.trim();
    if surface.is_empty() {
        return Ok(());
    }
    let label = label.trim();
    let mut forms: Vec<FormIn> = load_forms(database, word_id)
        .await?
        .into_iter()
        .map(|f| FormIn {
            surface: f.surface,
            label: Some(f.label),
        })
        .collect();
    let surface_search = normalize_lemma_search(surface);
    if !forms.iter().any(|f| {
        normalize_lemma_search(&f.surface) == surface_search
            && f.label.as_deref().unwrap_or("").trim() == label
    }) {
        forms.insert(
            0,
            FormIn {
                surface: surface.to_string(),
                label: if label.is_empty() {
                    None
                } else {
                    Some(label.to_string())
                },
            },
        );
    }
    replace_word_forms(database, word_id, &forms).await
}

/// Merge `source_id` into `target_id`, keeping `form_surface` as a searchable form.
async fn merge_word_into(
    database: &D1Database,
    source_id: &str,
    target_id: &str,
    form_surface: &str,
    form_label: &str,
) -> Result<()> {
    if source_id == target_id {
        return Ok(());
    }

    let source = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(source_id)])?
        .first::<WordRow>(None)
        .await?;
    let target = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(target_id)])?
        .first::<WordRow>(None)
        .await?;
    let (Some(source), Some(target)) = (source, target) else {
        return Ok(());
    };

    let learned = if source.learned != 0 || target.learned != 0 {
        1i64
    } else {
        0
    };
    let frequency_rank = match (source.frequency_rank, target.frequency_rank) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let mut forms: Vec<FormIn> = load_forms(database, target_id)
        .await?
        .into_iter()
        .map(|f| FormIn {
            surface: f.surface,
            label: Some(f.label),
        })
        .collect();
    let push_form = |forms: &mut Vec<FormIn>, surface: &str, label: &str| {
        let surface = surface.trim();
        if surface.is_empty() {
            return;
        }
        let label = label.trim();
        let key = normalize_lemma_search(surface);
        if forms.iter().any(|f| {
            normalize_lemma_search(&f.surface) == key
                && f.label.as_deref().unwrap_or("").trim() == label
        }) {
            return;
        }
        forms.push(FormIn {
            surface: surface.to_string(),
            label: if label.is_empty() {
                None
            } else {
                Some(label.to_string())
            },
        });
    };
    push_form(&mut forms, form_surface, form_label);
    for f in load_forms(database, source_id).await? {
        push_form(&mut forms, &f.surface, &f.label);
    }
    // Prefer the newly discovered surface at the front.
    if let Some(idx) = forms.iter().position(|f| {
        normalize_lemma_search(&f.surface) == normalize_lemma_search(form_surface)
            && f.label.as_deref().unwrap_or("").trim() == form_label.trim()
    }) {
        let item = forms.remove(idx);
        forms.insert(0, item);
    }
    replace_word_forms(database, target_id, &forms).await?;

    // Re-home translation links before deleting the source (CASCADE).
    let links = load_links(database, source_id).await.unwrap_or_default();
    for link in links {
        if link.id == target_id {
            continue;
        }
        let meta = if link.link_metadata.is_null() {
            None
        } else {
            Some(link.link_metadata.clone())
        };
        insert_link(database, target_id, &link.id, "translation", meta.as_ref()).await?;
    }

    let now = now_secs();
    database
        .prepare(
            "UPDATE words SET learned = ?, frequency_rank = ?, fixed = 0, updated_at = ? WHERE id = ?",
        )
        .bind(&[
            JsValue::from_f64(learned as f64),
            match frequency_rank {
                Some(r) => JsValue::from_f64(r as f64),
                None => JsValue::NULL,
            },
            JsValue::from_f64(now as f64),
            JsValue::from_str(target_id),
        ])?
        .run()
        .await?;

    database
        .prepare("DELETE FROM words WHERE id = ?")
        .bind(&[JsValue::from_str(source_id)])?
        .run()
        .await?;
    Ok(())
}

/// Rename lemma in place and keep the old surface as a form.
async fn rename_word_lemma(
    database: &D1Database,
    word_id: &str,
    new_lemma: &str,
    old_surface: &str,
    form_label: &str,
) -> Result<()> {
    let lemma = new_lemma.trim();
    let lemma_search = normalize_lemma_search(lemma);
    let now = now_secs();
    database
        .prepare(
            "UPDATE words SET lemma = ?, lemma_search = ?, fixed = 0, updated_at = ? WHERE id = ?",
        )
        .bind(&[
            JsValue::from_str(lemma),
            JsValue::from_str(&lemma_search),
            JsValue::from_f64(now as f64),
            JsValue::from_str(word_id),
        ])?
        .run()
        .await?;
    upsert_word_form(database, word_id, old_surface, form_label).await
}

async fn load_word_out(database: &D1Database, id: &str) -> Result<Option<WordOut>> {
    let row = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(id)])?
        .first::<WordRow>(None)
        .await?;
    Ok(row.as_ref().map(word_out))
}

fn flatten_glosses(senses: &[SenseIn]) -> String {
    let mut all = Vec::new();
    for sense in senses {
        for g in &sense.glosses_zh {
            let t = g.trim();
            if !t.is_empty() && !all.iter().any(|x: &String| x == t) {
                all.push(t.to_string());
            }
        }
    }
    serde_json::to_string(&all).unwrap_or_else(|_| "[]".into())
}

async fn replace_word_senses(
    database: &D1Database,
    word_id: &str,
    senses: &[SenseIn],
) -> Result<()> {
    let now = now_secs();
    // Delete examples via senses, then senses.
    database
        .prepare(
            "DELETE FROM word_sense_examples WHERE sense_id IN
             (SELECT id FROM word_senses WHERE word_id = ?)",
        )
        .bind(&[JsValue::from_str(word_id)])?
        .run()
        .await?;
    database
        .prepare("DELETE FROM word_senses WHERE word_id = ?")
        .bind(&[JsValue::from_str(word_id)])?
        .run()
        .await?;

    for (i, sense) in senses.iter().enumerate() {
        let glosses: Vec<String> = sense
            .glosses_zh
            .iter()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();
        if glosses.is_empty()
            && sense
                .notes
                .as_deref()
                .unwrap_or("")
                .trim()
                .is_empty()
            && sense
                .examples
                .as_ref()
                .map(|e| e.is_empty())
                .unwrap_or(true)
        {
            continue;
        }
        let sense_id = new_id("s");
        let glosses_json = serde_json::to_string(&glosses).unwrap_or_else(|_| "[]".into());
        let notes = sense.notes.as_deref().unwrap_or("").trim();
        database
            .prepare(
                "INSERT INTO word_senses (id, word_id, glosses_zh, notes, sort_order, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&[
                JsValue::from_str(&sense_id),
                JsValue::from_str(word_id),
                JsValue::from_str(&glosses_json),
                JsValue::from_str(notes),
                JsValue::from_f64(i as f64),
                JsValue::from_f64(now as f64),
                JsValue::from_f64(now as f64),
            ])?
            .run()
            .await?;

        if let Some(examples) = &sense.examples {
            for (j, ex) in examples.iter().enumerate() {
                let sentence = ex.sentence.trim();
                if sentence.is_empty() {
                    continue;
                }
                let ex_id = new_id("se");
                let translation = ex.translation_zh.as_deref().unwrap_or("").trim();
                database
                    .prepare(
                        "INSERT INTO word_sense_examples (id, sense_id, sentence, translation_zh, sort_order, created_at)
                         VALUES (?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&[
                        JsValue::from_str(&ex_id),
                        JsValue::from_str(&sense_id),
                        JsValue::from_str(sentence),
                        JsValue::from_str(translation),
                        JsValue::from_f64(j as f64),
                        JsValue::from_f64(now as f64),
                    ])?
                    .run()
                    .await?;
            }
        }
    }

    let explanations = flatten_glosses(senses);
    database
        .prepare("UPDATE words SET explanations_zh = ?, updated_at = ? WHERE id = ?")
        .bind(&[
            JsValue::from_str(&explanations),
            JsValue::from_f64(now as f64),
            JsValue::from_str(word_id),
        ])?
        .run()
        .await?;
    Ok(())
}

async fn replace_word_forms(
    database: &D1Database,
    word_id: &str,
    forms: &[FormIn],
) -> Result<()> {
    let now = now_secs();
    database
        .prepare("DELETE FROM word_forms WHERE word_id = ?")
        .bind(&[JsValue::from_str(word_id)])?
        .run()
        .await?;

    let mut seen = std::collections::HashSet::new();
    for (i, form) in forms.iter().enumerate() {
        let surface = form.surface.trim();
        if surface.is_empty() {
            continue;
        }
        let label = form.label.as_deref().unwrap_or("").trim();
        let surface_search = normalize_lemma_search(surface);
        if surface_search.is_empty() {
            continue;
        }
        let key = format!("{surface_search}\0{label}");
        if !seen.insert(key) {
            continue;
        }
        let id = new_id("f");
        database
            .prepare(
                "INSERT INTO word_forms (id, word_id, surface, surface_search, label, sort_order, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&[
                JsValue::from_str(&id),
                JsValue::from_str(word_id),
                JsValue::from_str(surface),
                JsValue::from_str(&surface_search),
                JsValue::from_str(label),
                JsValue::from_f64(i as f64),
                JsValue::from_f64(now as f64),
            ])?
            .run()
            .await?;
    }

    database
        .prepare("UPDATE words SET updated_at = ? WHERE id = ?")
        .bind(&[
            JsValue::from_f64(now as f64),
            JsValue::from_str(word_id),
        ])?
        .run()
        .await?;
    Ok(())
}

async fn put_word_senses(mut req: Request, env: &Env, id: &str) -> Result<Response> {
    let body: PutSensesBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    if body.senses.len() > 40 {
        return json_err(400, "at most 40 senses");
    }
    let database = db(env)?;
    let exists = database
        .prepare("SELECT id FROM words WHERE id = ?")
        .bind(&[JsValue::from_str(id)])?
        .first::<ExistingIdRow>(None)
        .await?;
    if exists.is_none() {
        return json_err(404, "word not found");
    }
    replace_word_senses(&database, id, &body.senses).await?;
    get_word(env, id).await
}

async fn put_word_forms(mut req: Request, env: &Env, id: &str) -> Result<Response> {
    let body: PutFormsBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    if body.forms.len() > 80 {
        return json_err(400, "at most 80 forms");
    }
    let database = db(env)?;
    let exists = database
        .prepare("SELECT id FROM words WHERE id = ?")
        .bind(&[JsValue::from_str(id)])?
        .first::<ExistingIdRow>(None)
        .await?;
    if exists.is_none() {
        return json_err(404, "word not found");
    }
    replace_word_forms(&database, id, &body.forms).await?;
    get_word(env, id).await
}

#[derive(Deserialize)]
struct ExistingIdRow {
    #[allow(dead_code)]
    id: String,
}

async fn load_links(database: &D1Database, id: &str) -> Result<Vec<LinkedWord>> {
    #[derive(Deserialize)]
    struct LinkJoin {
        id: String,
        language: String,
        lemma: String,
        pos: String,
        learned: i64,
        direction: String,
        link_metadata: String,
    }

    let outbound = database
        .prepare(
            "SELECT w.id, w.language, w.lemma, w.pos, w.learned, 'out' as direction, COALESCE(l.metadata, '{}') as link_metadata
             FROM word_links l JOIN words w ON w.id = l.to_word_id
             WHERE l.from_word_id = ?",
        )
        .bind(&[JsValue::from_str(id)])?
        .all()
        .await?
        .results::<LinkJoin>()?;

    let inbound = database
        .prepare(
            "SELECT w.id, w.language, w.lemma, w.pos, w.learned, 'in' as direction, COALESCE(l.metadata, '{}') as link_metadata
             FROM word_links l JOIN words w ON w.id = l.from_word_id
             WHERE l.to_word_id = ?",
        )
        .bind(&[JsValue::from_str(id)])?
        .all()
        .await?
        .results::<LinkJoin>()?;

    let mut out = Vec::new();
    for r in outbound.into_iter().chain(inbound.into_iter()) {
        let link_metadata =
            serde_json::from_str(&r.link_metadata).unwrap_or(json!({}));
        let lemma = normalize_lemma_casing(&r.language, &r.pos, &r.lemma);
        out.push(LinkedWord {
            id: r.id,
            language: r.language,
            lemma,
            pos: r.pos,
            learned: r.learned != 0,
            direction: r.direction,
            link_metadata,
        });
    }
    Ok(out)
}

async fn create_word(mut req: Request, env: &Env) -> Result<Response> {
    let body: CreateWordBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    if !matches!(body.language.as_str(), "de" | "en" | "ja") {
        return json_err(400, "language must be de, en, or ja");
    }
    if body.lemma.trim().is_empty() {
        return json_err(400, "lemma required");
    }

    let database = db(env)?;
    let now = now_secs();
    let id = new_id("w");
    let pos = normalize_pos(body.pos.as_deref().unwrap_or("other"));
    let lemma = normalize_lemma_casing(&body.language, &pos, body.lemma.trim());
    let lemma_search = normalize_lemma_search(&lemma);
    let glosses = body.explanations_zh.clone().unwrap_or_default();
    let explanations = serde_json::to_string(&glosses).unwrap_or_else(|_| "[]".into());
    let metadata =
        serde_json::to_string(&body.metadata.unwrap_or(json!({}))).unwrap_or_else(|_| "{}".into());
    let learned = if body.learned.unwrap_or(false) {
        1i64
    } else {
        0
    };
    let frequency_rank = body.frequency_rank.filter(|n| *n >= 1);
    let rank_bind = match frequency_rank {
        Some(r) => JsValue::from_f64(r as f64),
        None => JsValue::NULL,
    };

    // Block duplicates: same language + lemma_search (any POS) returns existing.
    if let Some(existing) = find_word_by_lemma(&database, &body.language, &lemma_search).await? {
        if let Some(links) = body.link_to {
            for to_id in links {
                let _ = insert_link(&database, &existing.id, &to_id, "translation", None).await;
            }
        }
        return get_word(env, &existing.id).await;
    }

    database
        .prepare(
            "INSERT INTO words (id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, frequency_rank, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&id),
            JsValue::from_str(&body.language),
            JsValue::from_str(&lemma),
            JsValue::from_str(&lemma_search),
            JsValue::from_str(&pos),
            JsValue::from_f64(learned as f64),
            JsValue::from_str(&explanations),
            JsValue::from_str(&metadata),
            rank_bind,
            JsValue::from_f64(now as f64),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;

    // Seed a sense from flat glosses when provided.
    if !glosses.is_empty() {
        let _ = replace_word_senses(
            &database,
            &id,
            &[SenseIn {
                glosses_zh: glosses,
                notes: None,
                examples: None,
            }],
        )
        .await;
    }

    if let Some(links) = body.link_to {
        for to_id in links {
            let _ = insert_link(&database, &id, &to_id, "translation", None).await;
        }
    }

    // Same enrichment path as cron / POST …/fix / missing-article repair.
    match fix_word_by_id(env, &id).await {
        Ok(Some((final_id, _))) => get_word(env, &final_id).await,
        Ok(None) => get_word(env, &id).await,
        Err(err) => {
            console_error!("create_word enrich failed id={id}: {err}");
            get_word(env, &id).await
        }
    }
}

/// Any POS — used to stop writing duplicate lemmas.
async fn find_word_by_lemma(
    database: &D1Database,
    language: &str,
    lemma_search: &str,
) -> Result<Option<WordRow>> {
    let row = database
        .prepare(&format!(
            "{WORD_SELECT} WHERE language = ? AND lemma_search = ? ORDER BY created_at ASC, id ASC LIMIT 1"
        ))
        .bind(&[
            JsValue::from_str(language),
            JsValue::from_str(lemma_search),
        ])?
        .first::<WordRow>(None)
        .await?;
    Ok(row)
}

async fn insert_link(
    database: &D1Database,
    from_id: &str,
    to_id: &str,
    relation: &str,
    metadata: Option<&Value>,
) -> Result<()> {
    if from_id == to_id {
        return Ok(());
    }
    let id = new_id("l");
    let now = now_secs();
    let meta_str = metadata
        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".into()))
        .unwrap_or_else(|| "{}".into());
    let _ = database
        .prepare(
            "INSERT OR IGNORE INTO word_links (id, from_word_id, to_word_id, relation, metadata, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&id),
            JsValue::from_str(from_id),
            JsValue::from_str(to_id),
            JsValue::from_str(relation),
            JsValue::from_str(&meta_str),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;
    Ok(())
}

async fn patch_word(mut req: Request, env: &Env, id: &str) -> Result<Response> {
    let body: PatchWordBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    let database = db(env)?;
    let existing = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(id)])?
        .first::<WordRow>(None)
        .await?;
    let Some(existing) = existing else {
        return json_err(404, "word not found");
    };

    let pos = body
        .pos
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| existing.pos.clone());
    let lemma_raw = body
        .lemma
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&existing.lemma);
    let lemma = normalize_lemma_casing(&existing.language, &pos, lemma_raw);
    let lemma_search = normalize_lemma_search(&lemma);
    if lemma_search != existing.lemma_search {
        if let Some(other) =
            find_word_by_lemma(&database, &existing.language, &lemma_search).await?
        {
            if other.id != id {
                return json_err(409, "another word with this lemma already exists");
            }
        }
    }
    let learned = body
        .learned
        .map(|b| if b { 1i64 } else { 0 })
        .unwrap_or(existing.learned);
    let patched_glosses = body.explanations_zh.clone();
    let explanations = if let Some(ref zh) = patched_glosses {
        serde_json::to_string(zh).unwrap_or_else(|_| existing.explanations_zh.clone())
    } else {
        existing.explanations_zh.clone()
    };
    let metadata = if let Some(meta) = body.metadata {
        serde_json::to_string(&meta).unwrap_or_else(|_| existing.metadata.clone())
    } else {
        existing.metadata.clone()
    };
    let frequency_rank = body.frequency_rank.or(existing.frequency_rank);
    let fixed = body
        .fixed
        .map(|b| if b { 1i64 } else { 0 })
        .unwrap_or(existing.fixed);
    let now = now_secs();

    database
        .prepare(
            "UPDATE words SET lemma = ?, lemma_search = ?, pos = ?, learned = ?, explanations_zh = ?, metadata = ?, frequency_rank = ?, fixed = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&[
            JsValue::from_str(&lemma),
            JsValue::from_str(&lemma_search),
            JsValue::from_str(&pos),
            JsValue::from_f64(learned as f64),
            JsValue::from_str(&explanations),
            JsValue::from_str(&metadata),
            match frequency_rank {
                Some(r) => JsValue::from_f64(r as f64),
                None => JsValue::NULL,
            },
            JsValue::from_f64(fixed as f64),
            JsValue::from_f64(now as f64),
            JsValue::from_str(id),
        ])?
        .run()
        .await?;

    // Keep a single sense in sync when flat glosses are patched (legacy clients).
    if let Some(zh) = patched_glosses {
        let existing_senses = load_senses(&database, id).await?;
        if existing_senses.is_empty() || existing_senses.len() == 1 {
            let notes = existing_senses
                .first()
                .map(|s| s.notes.clone())
                .filter(|n| !n.is_empty());
            let examples = existing_senses.first().map(|s| {
                s.examples
                    .iter()
                    .map(|e| SenseExampleIn {
                        sentence: e.sentence.clone(),
                        translation_zh: Some(e.translation_zh.clone()),
                    })
                    .collect::<Vec<_>>()
            });
            let _ = replace_word_senses(
                &database,
                id,
                &[SenseIn {
                    glosses_zh: zh,
                    notes,
                    examples,
                }],
            )
            .await;
        }
    }

    get_word(env, id).await
}

async fn create_link(mut req: Request, env: &Env) -> Result<Response> {
    let body: LinkBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    let relation = body.relation.unwrap_or_else(|| "translation".into());
    let database = db(env)?;
    insert_link(
        &database,
        &body.from_word_id,
        &body.to_word_id,
        &relation,
        body.metadata.as_ref(),
    )
    .await?;
    crate::json_response(
        200,
        &json!({ "ok": true, "from_word_id": body.from_word_id, "to_word_id": body.to_word_id, "relation": relation }),
    )
}

async fn delete_link(mut req: Request, env: &Env) -> Result<Response> {
    let body: LinkBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    let relation = body.relation.unwrap_or_else(|| "translation".into());
    let database = db(env)?;
    database
        .prepare(
            "DELETE FROM word_links WHERE from_word_id = ? AND to_word_id = ? AND relation = ?",
        )
        .bind(&[
            JsValue::from_str(&body.from_word_id),
            JsValue::from_str(&body.to_word_id),
            JsValue::from_str(&relation),
        ])?
        .run()
        .await?;
    crate::json_response(200, &json!({ "ok": true }))
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    fields.push(cur.trim().to_string());
    fields
}

fn header_index(headers: &[String], names: &[&str]) -> Option<usize> {
    headers.iter().position(|h| {
        let n = h.trim().to_lowercase();
        names.iter().any(|c| n == *c)
    })
}

/// Returns `(word_id, overwritten)`.
async fn upsert_de_word(
    database: &D1Database,
    lemma: &str,
    pos: &str,
    learned: bool,
    explanations_zh: &[String],
    metadata: Value,
    frequency_rank: Option<i64>,
) -> Result<(String, bool)> {
    let lemma = normalize_lemma_casing("de", pos, lemma);
    let lemma_search = normalize_lemma_search(&lemma);
    let now = now_secs();
    let explanations = serde_json::to_string(explanations_zh).unwrap_or_else(|_| "[]".into());
    let meta_str = serde_json::to_string(&metadata).unwrap_or_else(|_| "{}".into());
    let rank_bind = match frequency_rank {
        Some(r) => JsValue::from_f64(r as f64),
        None => JsValue::NULL,
    };

    // Same lemma (any POS) → update existing instead of writing a duplicate.
    if let Some(existing) = find_word_by_lemma(database, "de", &lemma_search).await? {
        let rank_bind = match frequency_rank.or(existing.frequency_rank) {
            Some(r) => JsValue::from_f64(r as f64),
            None => JsValue::NULL,
        };
        database
            .prepare(
                "UPDATE words SET lemma = ?, pos = ?, learned = ?, explanations_zh = ?, metadata = ?, frequency_rank = ?, updated_at = ?
                 WHERE id = ?",
            )
            .bind(&[
                JsValue::from_str(&lemma),
                JsValue::from_str(pos),
                JsValue::from_f64(if learned { 1.0 } else { 0.0 }),
                JsValue::from_str(&explanations),
                JsValue::from_str(&meta_str),
                rank_bind,
                JsValue::from_f64(now as f64),
                JsValue::from_str(&existing.id),
            ])?
            .run()
            .await?;
        // Overwrite translation links on re-import.
        database
            .prepare("DELETE FROM word_links WHERE from_word_id = ? AND relation = 'translation'")
            .bind(&[JsValue::from_str(&existing.id)])?
            .run()
            .await?;
        if !explanations_zh.is_empty() {
            let _ = replace_word_senses(
                database,
                &existing.id,
                &[SenseIn {
                    glosses_zh: explanations_zh.to_vec(),
                    notes: None,
                    examples: None,
                }],
            )
            .await;
        }
        let _ = seed_forms_from_metadata(database, &existing.id, &metadata).await;
        return Ok((existing.id, true));
    }

    let id = new_id("w");
    database
        .prepare(
            "INSERT INTO words (id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, frequency_rank, created_at, updated_at)
             VALUES (?, 'de', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&id),
            JsValue::from_str(&lemma),
            JsValue::from_str(&lemma_search),
            JsValue::from_str(pos),
            JsValue::from_f64(if learned { 1.0 } else { 0.0 }),
            JsValue::from_str(&explanations),
            JsValue::from_str(&meta_str),
            rank_bind,
            JsValue::from_f64(now as f64),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;
    if !explanations_zh.is_empty() {
        let _ = replace_word_senses(
            database,
            &id,
            &[SenseIn {
                glosses_zh: explanations_zh.to_vec(),
                notes: None,
                examples: None,
            }],
        )
        .await;
    }
    let _ = seed_forms_from_metadata(database, &id, &metadata).await;
    Ok((id, false))
}

async fn seed_forms_from_metadata(
    database: &D1Database,
    word_id: &str,
    metadata: &Value,
) -> Result<()> {
    let mut forms: Vec<FormIn> = load_forms(database, word_id)
        .await?
        .into_iter()
        .map(|f| FormIn {
            surface: f.surface,
            label: Some(f.label),
        })
        .collect();

    if let Some(pp) = metadata.get("participle_ii").and_then(|v| v.as_str()) {
        let t = pp.trim();
        if !t.is_empty()
            && !forms.iter().any(|f| {
                normalize_lemma_search(&f.surface) == normalize_lemma_search(t)
                    && f.label.as_deref().unwrap_or("") == "Partizip II"
            })
        {
            forms.push(FormIn {
                surface: t.to_string(),
                label: Some("Partizip II".into()),
            });
        }
    }
    if let Some(pl) = metadata.get("plural").and_then(|v| v.as_str()) {
        let t = pl.trim();
        if !t.is_empty()
            && !forms.iter().any(|f| {
                normalize_lemma_search(&f.surface) == normalize_lemma_search(t)
                    && f.label.as_deref().unwrap_or("") == "Plural"
            })
        {
            forms.push(FormIn {
                surface: t.to_string(),
                label: Some("Plural".into()),
            });
        }
    }

    replace_word_forms(database, word_id, &forms).await
}

async fn apply_frequency_ranks(mut req: Request, env: &Env) -> Result<Response> {
    let body: FrequencyBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    if !matches!(body.language.as_str(), "de" | "en" | "ja") {
        return json_err(400, "language must be de, en, or ja");
    }
    if body.ranks.is_empty() {
        return json_err(400, "ranks map required");
    }
    if body.ranks.len() > 80 {
        return json_err(400, "at most 80 ranks per request");
    }

    let database = db(env)?;
    let now = now_secs() as f64;
    let mut statements = Vec::with_capacity(body.ranks.len());
    for (lemma_search, rank) in &body.ranks {
        let key = normalize_lemma_search(lemma_search);
        if key.is_empty() || *rank < 1 {
            continue;
        }
        // One UPDATE per lemma — batched below so the Worker stays under CPU limits.
        statements.push(
            database
                .prepare(
                    "UPDATE words SET frequency_rank = ?, updated_at = ?
                     WHERE language = ? AND lemma_search = ?",
                )
                .bind(&[
                    JsValue::from_f64(*rank as f64),
                    JsValue::from_f64(now),
                    JsValue::from_str(&body.language),
                    JsValue::from_str(&key),
                ])?,
        );
    }

    let updated = if statements.is_empty() {
        0u32
    } else {
        let results = database.batch(statements).await?;
        results
            .iter()
            .map(|r| {
                r.meta()
                    .ok()
                    .flatten()
                    .and_then(|m| m.changes.or(m.rows_written))
                    .unwrap_or(0)
            })
            .sum::<usize>() as u32
    };

    crate::json_response(
        200,
        &json!({
            "updated": updated,
            "submitted": body.ranks.len(),
        }),
    )
}

async fn upsert_en_and_link(
    database: &D1Database,
    de_id: &str,
    en_lemma: &str,
    pos: &str,
) -> Result<()> {
    if en_lemma.trim().is_empty() {
        return Ok(());
    }
    let lemma = normalize_lemma_casing("en", pos, en_lemma.trim());
    // Strip leading "to " for verbs when storing search, but keep display lemma.
    let lemma_search = normalize_lemma_search(&lemma);
    let now = now_secs();

    let en_id = if let Some(existing) = find_word_by_lemma(database, "en", &lemma_search).await? {
        database
            .prepare("UPDATE words SET lemma = ?, pos = ?, updated_at = ? WHERE id = ?")
            .bind(&[
                JsValue::from_str(&lemma),
                JsValue::from_str(pos),
                JsValue::from_f64(now as f64),
                JsValue::from_str(&existing.id),
            ])?
            .run()
            .await?;
        existing.id
    } else {
        let id = new_id("w");
        database
            .prepare(
                "INSERT INTO words (id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, created_at, updated_at)
                 VALUES (?, 'en', ?, ?, ?, 0, '[]', '{}', ?, ?)",
            )
            .bind(&[
                JsValue::from_str(&id),
                JsValue::from_str(&lemma),
                JsValue::from_str(&lemma_search),
                JsValue::from_str(pos),
                JsValue::from_f64(now as f64),
                JsValue::from_f64(now as f64),
            ])?
            .run()
            .await?;
        id
    };

    insert_link(database, de_id, &en_id, "translation", None).await
}

async fn import_csv(mut req: Request, env: &Env) -> Result<Response> {
    let body: ImportBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    let pos = body.pos.trim().to_lowercase();
    if !matches!(pos.as_str(), "verb" | "noun" | "adjective" | "adverb") {
        return json_err(400, "pos must be verb, noun, adjective, or adverb");
    }

    let lines: Vec<&str> = body
        .csv
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 2 {
        return json_err(400, "CSV must include a header and at least one row");
    }

    let headers = parse_csv_line(lines[0]);
    let remembered_i = header_index(&headers, &["remembered", "learned"]);
    let word_i = header_index(&headers, &["word", "lemma", "german"]);
    let Some(word_i) = word_i else {
        return json_err(400, "CSV missing word column");
    };

    let en_i = header_index(&headers, &["english meaning", "meaning", "english", "en"]);
    let zh_i = header_index(
        &headers,
        &["chinese meaning", "含义", "解释", "chinese", "zh"],
    );
    let participle_i = header_index(&headers, &["partizip ii", "participle", "participle_ii"]);
    let verb_type_i = header_index(&headers, &["verb type", "verb_type", "type"]);
    let gender_i = header_index(&headers, &["gender", "artikel", "article"]);
    let plural_i = header_index(&headers, &["plural", "pluralform"]);
    let freq_rank_i = header_index(
        &headers,
        &[
            "frequency_rank",
            "freq_rank",
            "rank",
            "usage_rank",
            "häufigkeit",
            "haufigkeit",
        ],
    );

    let data_rows = lines.len().saturating_sub(1);
    // Keep each Worker invocation under D1 subrequest limits; clients should batch.
    if data_rows > 40 {
        return json_err(
            400,
            format!(
                "batch too large ({data_rows} rows). Send at most 40 data rows per request (keep the header)."
            ),
        );
    }

    let database = db(env)?;
    let mut imported = 0u32;
    let mut linked_en = 0u32;
    let mut overwritten = 0u32;
    let mut errors: Vec<String> = Vec::new();

    for (idx, line) in lines.iter().skip(1).enumerate() {
        let row_num = idx + 2;
        let cols = parse_csv_line(line);
        let lemma = cols.get(word_i).map(|s| s.as_str()).unwrap_or("").trim();
        if lemma.is_empty() {
            continue;
        }

        let learned = remembered_i
            .and_then(|i| cols.get(i))
            .map(|s| parse_boolish(s))
            .unwrap_or(false);

        let en_raw = en_i.and_then(|i| cols.get(i)).cloned().unwrap_or_default();
        let zh_raw = zh_i.and_then(|i| cols.get(i)).cloned().unwrap_or_default();
        let explanations_zh = split_slash_parts(&zh_raw);
        let en_parts = split_slash_parts(&en_raw);

        let mut metadata = json!({});
        if pos == "verb" {
            if let Some(i) = participle_i {
                if let Some(v) = cols.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    metadata["participle_ii"] = json!(v);
                }
            }
            if let Some(i) = verb_type_i {
                if let Some(v) = cols.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    let lower = v.to_lowercase();
                    let vt = if lower.contains("stark") {
                        "starke"
                    } else if lower.contains("schwach") {
                        "schwache"
                    } else {
                        &lower
                    };
                    metadata["verb_type"] = json!(vt);
                }
            }
            if let Some((prefix, _)) = lemma.split_once('/') {
                if !prefix.is_empty() {
                    metadata["separable_prefix"] = json!(prefix);
                }
            }
        } else if pos == "noun" {
            if let Some(i) = gender_i {
                if let Some(v) = cols
                    .get(i)
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                {
                    metadata["gender"] = json!(v);
                }
            }
            if let Some(i) = plural_i {
                if let Some(v) = cols.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    metadata["plural"] = json!(v);
                }
            }
        }

        let frequency_rank = freq_rank_i
            .and_then(|i| cols.get(i))
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|n| *n > 0);

        match upsert_de_word(
            &database,
            lemma,
            &pos,
            learned,
            &explanations_zh,
            metadata,
            frequency_rank,
        )
        .await
        {
            Ok((de_id, was_overwrite)) => {
                imported += 1;
                if was_overwrite {
                    overwritten += 1;
                }
                for en in &en_parts {
                    match upsert_en_and_link(&database, &de_id, en, &pos).await {
                        Ok(()) => linked_en += 1,
                        Err(e) => {
                            let msg = format!("{e}");
                            errors.push(format!("row {row_num} EN link '{en}': {msg}"));
                            if msg.contains("Too many API requests") {
                                return crate::json_response(
                                    200,
                                    &json!({
                                        "imported": imported,
                                        "linked_en": linked_en,
                                        "overwritten": overwritten,
                                        "errors": errors,
                                        "truncated": true,
                                    }),
                                );
                            }
                        }
                    }
                }
            }
            Err(e) => {
                let msg = format!("{e}");
                errors.push(format!("row {row_num} ({lemma}): {msg}"));
                if msg.contains("Too many API requests") {
                    return crate::json_response(
                        200,
                        &json!({
                            "imported": imported,
                            "linked_en": linked_en,
                            "overwritten": overwritten,
                            "errors": errors,
                            "truncated": true,
                        }),
                    );
                }
            }
        }
    }

    crate::json_response(
        200,
        &json!({
            "imported": imported,
            "linked_en": linked_en,
            "overwritten": overwritten,
            "errors": errors,
            "truncated": false,
        }),
    )
}

/// Wikimedia requires a descriptive User-Agent with contact info; bare Worker
/// fetches are rejected with HTTP 403.
/// https://foundation.wikimedia.org/wiki/Policy:Wikimedia_Foundation_User-Agent_Policy
const WIKTIONARY_USER_AGENT: &str =
    "api-zhongli/1.0 (https://zhongli.dev; germanysoftwareengineer@gmail.com)";

async fn fetch_wiktionary(url: &str) -> Result<Response> {
    let headers = Headers::new();
    headers.set("User-Agent", WIKTIONARY_USER_AGENT)?;
    headers.set("Accept", "application/json")?;
    let request = Request::new_with_init(
        url,
        RequestInit::new()
            .with_method(Method::Get)
            .with_headers(headers),
    )?;
    Fetch::Request(request).send().await
}

async fn wiktionary_proxy(req: &Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let lemma = url
        .query_pairs()
        .find(|(k, _)| k == "lemma")
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    let lang = url
        .query_pairs()
        .find(|(k, _)| k == "lang")
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| "de".into());
    let want_candidates = url
        .query_pairs()
        .any(|(k, v)| k == "candidates" && (v == "1" || v == "true"));

    if lemma.trim().is_empty() {
        return json_err(400, "lemma required");
    }

    let clean = lemma.replace('/', "");
    let encoded = urlencoding_encode(&clean);
    let wiki_lang = match lang.as_str() {
        "de" => "de",
        "en" => "en",
        "ja" => "ja",
        _ => "en",
    };

    // Definitions from language-specific Wiktionary REST (when available).
    let def_url =
        format!("https://{wiki_lang}.wiktionary.org/api/rest_v1/page/definition/{encoded}");
    let en_def_url = format!("https://en.wiktionary.org/api/rest_v1/page/definition/{encoded}");

    let mut definitions = Value::Null;
    let mut examples: Vec<String> = Vec::new();
    let mut audio: Vec<String> = Vec::new();

    if let Ok(mut resp) = fetch_wiktionary(&def_url).await {
        if resp.status_code() >= 200 && resp.status_code() < 300 {
            if let Ok(body) = resp.json::<Value>().await {
                definitions = body.clone();
                collect_examples_and_audio(&body, &mut examples, &mut audio);
            }
        }
    }

    // Also try English Wiktionary for glosses of foreign lemmas.
    let mut en_definitions = Value::Null;
    if wiki_lang != "en" {
        if let Ok(mut resp) = fetch_wiktionary(&en_def_url).await {
            if resp.status_code() >= 200 && resp.status_code() < 300 {
                if let Ok(body) = resp.json::<Value>().await {
                    en_definitions = body.clone();
                    collect_examples_and_audio(&body, &mut examples, &mut audio);
                }
            }
        }
    }

    let mut candidates: Vec<Value> = Vec::new();
    if want_candidates {
        let is_admin = require_admin(env, req).is_ok();
        if is_admin {
            // MediaWiki search on English Wiktionary for candidate EN lemmas.
            let search_url = format!(
                "https://en.wiktionary.org/w/api.php?action=query&list=search&srsearch={encoded}&srlimit=8&format=json"
            );
            if let Ok(mut resp) = fetch_wiktionary(&search_url).await {
                if let Ok(body) = resp.json::<Value>().await {
                    if let Some(arr) = body.pointer("/query/search").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(title) = item.get("title").and_then(|t| t.as_str()) {
                                // Skip non-main namespace and the German lemma itself when identical.
                                if title.contains(':') {
                                    continue;
                                }
                                candidates.push(json!({
                                    "lemma": title,
                                    "language": "en",
                                    "source": "wiktionary_search",
                                }));
                            }
                        }
                    }
                }
            }
            // Extract short gloss-like strings from EN definitions as soft candidates.
            extract_gloss_candidates(&en_definitions, &mut candidates);
            extract_gloss_candidates(&definitions, &mut candidates);
        }
    }

    crate::json_response(
        200,
        &json!({
            "lemma": lemma,
            "language": lang,
            "definitions": definitions,
            "en_definitions": en_definitions,
            "examples": examples,
            "audio": audio,
            "candidates": candidates,
        }),
    )
}

fn urlencoding_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn collect_examples_and_audio(body: &Value, examples: &mut Vec<String>, audio: &mut Vec<String>) {
    fn walk(v: &Value, examples: &mut Vec<String>, audio: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                if let Some(Value::String(ex)) = map.get("example") {
                    if examples.len() < 12 {
                        examples.push(ex.clone());
                    }
                }
                if let Some(Value::Array(arr)) = map.get("examples") {
                    for item in arr {
                        if let Value::String(ex) = item {
                            if examples.len() < 12 {
                                examples.push(ex.clone());
                            }
                        }
                    }
                }
                if let Some(Value::String(url)) = map.get("url") {
                    if url.contains(".ogg")
                        || url.contains(".mp3")
                        || url.contains("upload.wikimedia")
                    {
                        if audio.len() < 6 {
                            audio.push(url.clone());
                        }
                    }
                }
                for val in map.values() {
                    walk(val, examples, audio);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, examples, audio);
                }
            }
            _ => {}
        }
    }
    walk(body, examples, audio);
}

fn extract_gloss_candidates(body: &Value, candidates: &mut Vec<Value>) {
    fn walk(v: &Value, candidates: &mut Vec<Value>) {
        match v {
            Value::Object(map) => {
                if let Some(Value::String(def)) = map.get("definition") {
                    // Pull simple English-looking tokens from definition HTML/text.
                    let plain = strip_tags(def);
                    for part in plain.split(&[':', ';', ',', '('][..]) {
                        let t = part.trim();
                        if t.len() >= 2
                            && t.len() <= 40
                            && t.chars()
                                .all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-')
                            && t.chars().any(|c| c.is_ascii_alphabetic())
                        {
                            let lemma = t.trim().to_string();
                            if !candidates.iter().any(|c| c["lemma"] == lemma)
                                && candidates.len() < 16
                            {
                                candidates.push(json!({
                                    "lemma": lemma,
                                    "language": "en",
                                    "source": "wiktionary_gloss",
                                }));
                            }
                        }
                    }
                }
                for val in map.values() {
                    walk(val, candidates);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, candidates);
                }
            }
            _ => {}
        }
    }
    walk(body, candidates);
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn normalize_translate_lang(raw: &str) -> String {
    let t = raw.trim().to_lowercase();
    match t.as_str() {
        "zh" | "zh-cn" | "zh_hans" | "chinese" => "zh-Hans".into(),
        "zh-tw" | "zh-hk" | "zh_hant" => "zh-Hant".into(),
        other => other.to_string(),
    }
}

fn cache_key(from: &str, to: &str, text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(from.as_bytes());
    hasher.update([0]);
    hasher.update(to.as_bytes());
    hasher.update([0]);
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Deserialize)]
struct CacheRow {
    translated_text: String,
}

async fn translate_texts(mut req: Request, env: &Env) -> Result<Response> {
    let body: TranslateBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    if body.texts.is_empty() {
        return json_err(400, "texts required");
    }
    if body.texts.len() > TRANSLATE_MAX_ITEMS {
        return json_err(
            400,
            format!("at most {TRANSLATE_MAX_ITEMS} texts per request"),
        );
    }

    let to = normalize_translate_lang(body.to.as_deref().unwrap_or("zh-Hans"));
    let from_raw = body
        .from
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_translate_lang);

    let mut cleaned: Vec<String> = Vec::with_capacity(body.texts.len());
    for raw in &body.texts {
        let text = strip_tags(raw)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            cleaned.push(String::new());
            continue;
        }
        if text.chars().count() > TRANSLATE_MAX_CHARS {
            return json_err(
                400,
                format!("each text must be ≤ {TRANSLATE_MAX_CHARS} characters"),
            );
        }
        cleaned.push(text);
    }

    let key = match env.secret("AZURE_TRANSLATOR_KEY") {
        Ok(v) => v.to_string(),
        Err(_) => {
            return json_err(
                503,
                "translation unavailable (missing AZURE_TRANSLATOR_KEY)",
            )
        }
    };
    let region = env
        .secret("AZURE_TRANSLATOR_REGION")
        .map(|v| v.to_string())
        .ok()
        .or_else(|| {
            env.var("AZURE_TRANSLATOR_REGION")
                .ok()
                .map(|v| v.to_string())
        })
        .unwrap_or_else(|| "global".into());

    let database = db(env)?;
    let from_key = from_raw.clone().unwrap_or_else(|| "auto".into());

    // Resolve cache hits first.
    let mut translations: Vec<Value> = vec![Value::Null; cleaned.len()];
    let mut miss_indices: Vec<usize> = Vec::new();
    let mut miss_texts: Vec<String> = Vec::new();

    for (i, text) in cleaned.iter().enumerate() {
        if text.is_empty() {
            translations[i] = json!({
                "text": "",
                "translated": "",
                "from": from_key,
                "to": to,
                "cached": false,
            });
            continue;
        }
        let id = cache_key(&from_key, &to, text);
        let hit = database
            .prepare("SELECT translated_text FROM translation_cache WHERE id = ?")
            .bind(&[JsValue::from_str(&id)])?
            .first::<CacheRow>(None)
            .await
            .ok()
            .flatten();
        if let Some(row) = hit {
            translations[i] = json!({
                "text": text,
                "translated": row.translated_text,
                "from": from_key,
                "to": to,
                "cached": true,
            });
        } else {
            miss_indices.push(i);
            miss_texts.push(text.clone());
        }
    }

    if !miss_texts.is_empty() {
        let mut url = format!("{AZURE_TRANSLATE_URL}&to={to}");
        if let Some(ref from) = from_raw {
            url.push_str("&from=");
            url.push_str(from);
        }

        let azure_body: Vec<Value> = miss_texts.iter().map(|t| json!({ "Text": t })).collect();

        let headers = Headers::new();
        headers.set("Ocp-Apim-Subscription-Key", &key)?;
        headers.set("Ocp-Apim-Subscription-Region", &region)?;
        headers.set("Content-Type", "application/json")?;
        headers.set("User-Agent", WIKTIONARY_USER_AGENT)?;

        let request = Request::new_with_init(
            &url,
            RequestInit::new()
                .with_method(Method::Post)
                .with_headers(headers)
                .with_body(Some(JsValue::from_str(
                    &serde_json::to_string(&azure_body).unwrap_or_else(|_| "[]".into()),
                ))),
        )?;

        let mut resp = match Fetch::Request(request).send().await {
            Ok(r) => r,
            Err(e) => {
                console_error!("azure translator fetch failed: {e}");
                return json_err(502, "translation upstream failed");
            }
        };

        if resp.status_code() < 200 || resp.status_code() >= 300 {
            let detail = resp.text().await.unwrap_or_default();
            console_error!(
                "azure translator HTTP {}: {}",
                resp.status_code(),
                detail.chars().take(300).collect::<String>()
            );
            let msg = if resp.status_code() == 403 {
                "translation quota exceeded or key rejected"
            } else {
                "translation upstream error"
            };
            return json_err(502, msg);
        }

        let billed_chars: u64 = miss_texts.iter().map(|t| t.chars().count() as u64).sum();
        crate::usage::record_azure_chars(env, billed_chars).await;

        let azure_json: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => return json_err(502, "invalid translation response"),
        };

        let rows = match azure_json.as_array() {
            Some(a) if a.len() == miss_texts.len() => a,
            _ => return json_err(502, "unexpected translation response shape"),
        };

        let now = now_secs();
        for (j, row) in rows.iter().enumerate() {
            let i = miss_indices[j];
            let source = &miss_texts[j];
            let translated = row
                .pointer("/translations/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let detected = row
                .pointer("/detectedLanguage/language")
                .and_then(|v| v.as_str())
                .unwrap_or(from_key.as_str())
                .to_string();

            let id = cache_key(&from_key, &to, source);
            let _ = database
                .prepare(
                    "INSERT OR REPLACE INTO translation_cache
                     (id, source_lang, target_lang, source_text, translated_text, created_at)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(&[
                    JsValue::from_str(&id),
                    JsValue::from_str(&from_key),
                    JsValue::from_str(&to),
                    JsValue::from_str(source),
                    JsValue::from_str(&translated),
                    JsValue::from_f64(now as f64),
                ])?
                .run()
                .await;

            translations[i] = json!({
                "text": source,
                "translated": translated,
                "from": detected,
                "to": to,
                "cached": false,
            });
        }
    }

    crate::json_response(
        200,
        &json!({
            "translations": translations,
            "to": to,
        }),
    )
}

const AZURE_DICTIONARY_LOOKUP_URL: &str =
    "https://api.cognitive.microsofttranslator.com/dictionary/lookup?api-version=3.0";

fn normalize_pos(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "verb" => "verb".into(),
        "noun" | "n" => "noun".into(),
        "adjective" | "adj" => "adjective".into(),
        "adverb" | "adv" => "adverb".into(),
        _ => "other".into(),
    }
}

fn map_azure_pos(tag: &str) -> &'static str {
    match tag.trim().to_ascii_uppercase().as_str() {
        "ADJ" | "ADJECTIVE" => "adjective",
        "ADV" | "ADVERB" => "adverb",
        "NOUN" => "noun",
        "VERB" => "verb",
        _ => "other",
    }
}

fn map_dwds_pos(wortart: &str) -> Option<&'static str> {
    let w = wortart.to_lowercase();
    if w.contains("substantiv") || w.contains("nomen") {
        Some("noun")
    } else if w.contains("verb") {
        Some("verb")
    } else if w.contains("adjektiv") || w.contains("adj") {
        Some("adjective")
    } else if w.contains("adverb") {
        Some("adverb")
    } else {
        None
    }
}

fn normalize_gender_token(raw: &str) -> Option<&'static str> {
    match raw.trim().to_lowercase().as_str() {
        "m" | "maskulin" | "masculine" | "der" => Some("m"),
        "f" | "feminin" | "feminine" | "die" => Some("f"),
        "n" | "neutrum" | "neuter" | "das" => Some("n"),
        _ => None,
    }
}

fn metadata_string(meta: &Value, key: &str) -> Option<String> {
    meta.get(key).and_then(|v| match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    })
}

fn zh_lists_equivalent(current: &[String], proposed: &[String]) -> bool {
    let norm = |items: &[String]| -> Vec<String> {
        items
            .iter()
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(""))
            .filter(|s| !s.is_empty())
            .collect()
    };
    norm(current) == norm(proposed)
}

async fn fetch_json_get(url: &str) -> Option<Value> {
    let headers = Headers::new();
    let _ = headers.set("User-Agent", WIKTIONARY_USER_AGENT);
    let _ = headers.set("Accept", "application/json");
    let request = Request::new_with_init(
        url,
        RequestInit::new()
            .with_method(Method::Get)
            .with_headers(headers),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    resp.json::<Value>().await.ok()
}

async fn fetch_de_wiktionary_grammar(lemma: &str) -> (Option<String>, Option<String>) {
    let encoded = urlencoding_encode(&lemma.replace('/', ""));
    let url = format!(
        "https://de.wiktionary.org/w/api.php?action=parse&page={encoded}&prop=wikitext&format=json&redirects=1"
    );
    let body = match fetch_json_get(&url).await {
        Some(v) => v,
        None => return (None, None),
    };
    let wikitext = body
        .pointer("/parse/wikitext/*")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut gender: Option<String> = None;
    let mut plural: Option<String> = None;
    for token in ["Genus=", "Genus 1=", "Genus1="] {
        if let Some(rest) = wikitext.split(token).nth(1) {
            let raw = rest
                .split(|c: char| c == '|' || c == '}' || c == '\n')
                .next()
                .unwrap_or("");
            if let Some(g) = normalize_gender_token(raw) {
                gender = Some(g.to_string());
                break;
            }
        }
    }
    for token in ["Nominativ Plural=", "Nominativ Plural 1=", "Plural="] {
        if let Some(rest) = wikitext.split(token).nth(1) {
            let raw = rest
                .split(|c: char| c == '|' || c == '}' || c == '\n')
                .next()
                .unwrap_or("")
                .trim();
            if !raw.is_empty() && raw != "—" && raw != "-" && !raw.contains("{{") {
                plural = Some(raw.to_string());
                break;
            }
        }
    }
    (gender, plural)
}

async fn azure_credentials(env: &Env) -> Option<(String, String)> {
    let key = env.secret("AZURE_TRANSLATOR_KEY").ok()?.to_string();
    let region = env
        .secret("AZURE_TRANSLATOR_REGION")
        .map(|v| v.to_string())
        .ok()
        .or_else(|| {
            env.var("AZURE_TRANSLATOR_REGION")
                .ok()
                .map(|v| v.to_string())
        })
        .unwrap_or_else(|| "global".into());
    Some((key, region))
}

async fn azure_dictionary_lookup(
    env: &Env,
    from: &str,
    to: &str,
    text: &str,
) -> Option<Vec<(String, f64, Option<String>)>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (key, region) = azure_credentials(env).await?;
    let url = format!("{AZURE_DICTIONARY_LOOKUP_URL}&from={from}&to={to}");
    let headers = Headers::new();
    headers.set("Ocp-Apim-Subscription-Key", &key).ok()?;
    headers.set("Ocp-Apim-Subscription-Region", &region).ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("User-Agent", WIKTIONARY_USER_AGENT).ok()?;
    let body = json!([{ "Text": text }]);
    let request = Request::new_with_init(
        &url,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(&serde_json::to_string(&body).ok()?))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    crate::usage::record_azure_chars(env, text.chars().count() as u64).await;
    let azure_json: Value = resp.json().await.ok()?;
    let translations = azure_json
        .pointer("/0/translations")
        .and_then(|v| v.as_array())?;
    let mut out = Vec::new();
    for item in translations.iter().take(6) {
        let target = item
            .get("displayTarget")
            .or_else(|| item.get("normalizedTarget"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if target.is_empty() {
            continue;
        }
        let confidence = item
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let pos_tag = item
            .get("posTag")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push((target.to_string(), confidence, pos_tag));
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(crate) async fn azure_translate_one_public(
    env: &Env,
    from: &str,
    to: &str,
    text: &str,
) -> Option<String> {
    azure_translate_one(env, from, to, text).await
}

async fn azure_translate_one(env: &Env, from: &str, to: &str, text: &str) -> Option<String> {
    let text = strip_tags(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return None;
    }
    let database = db(env).ok()?;
    let from_key = normalize_translate_lang(from);
    let to_key = normalize_translate_lang(to);
    let id = cache_key(&from_key, &to_key, &text);
    if let Ok(Some(row)) = database
        .prepare("SELECT translated_text FROM translation_cache WHERE id = ?")
        .bind(&[JsValue::from_str(&id)])
        .ok()?
        .first::<CacheRow>(None)
        .await
    {
        return Some(row.translated_text);
    }
    let (key, region) = azure_credentials(env).await?;
    let url = format!("{AZURE_TRANSLATE_URL}&from={from_key}&to={to_key}");
    let headers = Headers::new();
    headers.set("Ocp-Apim-Subscription-Key", &key).ok()?;
    headers.set("Ocp-Apim-Subscription-Region", &region).ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("User-Agent", WIKTIONARY_USER_AGENT).ok()?;
    let body = json!([{ "Text": text }]);
    let request = Request::new_with_init(
        &url,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(&serde_json::to_string(&body).ok()?))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    crate::usage::record_azure_chars(env, text.chars().count() as u64).await;
    let azure_json: Value = resp.json().await.ok()?;
    let translated = azure_json
        .pointer("/0/translations/0/text")
        .and_then(|v| v.as_str())?
        .to_string();
    let now = now_secs();
    let _ = database
        .prepare(
            "INSERT OR REPLACE INTO translation_cache
             (id, source_lang, target_lang, source_text, translated_text, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&id),
            JsValue::from_str(&from_key),
            JsValue::from_str(&to_key),
            JsValue::from_str(&text),
            JsValue::from_str(&translated),
            JsValue::from_f64(now as f64),
        ])
        .ok()?
        .run()
        .await;
    Some(translated)
}

fn push_proposal(
    proposals: &mut Vec<Value>,
    kind: &str,
    current: Value,
    proposed: Value,
    confidence: &str,
    source: &str,
    reason: &str,
) {
    proposals.push(json!({
        "id": new_id("prop"),
        "kind": kind,
        "current": current,
        "proposed": proposed,
        "confidence": confidence,
        "source": source,
        "reason": reason,
    }));
}

async fn audit_word(env: &Env, id: &str) -> Result<Response> {
    let database = db(env)?;
    let row = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(id)])?
        .first::<WordRow>(None)
        .await?;
    let Some(row) = row else {
        return json_err(404, "word not found");
    };
    let word = word_out(&row);
    if word.fixed {
        return crate::json_response(
            200,
            &json!({
                "word_id": word.id,
                "fixed": true,
                "proposals": [],
            }),
        );
    }

    let links = load_links(&database, id).await.unwrap_or_default();
    let has_en_link = links.iter().any(|l| l.language == "en");
    let has_ja_link = links.iter().any(|l| l.language == "ja");
    let mut proposals: Vec<Value> = Vec::new();
    let clean_lemma = word.lemma.replace('/', "").trim().to_string();
    let encoded = urlencoding_encode(&clean_lemma);

    // DWDS: lemma + POS + frequency (German only).
    if word.language == "de" && !clean_lemma.is_empty() {
        if let Some(snippet) =
            fetch_json_get(&format!("https://www.dwds.de/api/wb/snippet/?q={encoded}")).await
        {
            if let Some(arr) = snippet.as_array() {
                if let Some(best) = arr.iter().find(|item| {
                    item.get("lemma")
                        .and_then(|v| v.as_str())
                        .map(|s| !s.is_empty())
                        .unwrap_or(false)
                }) {
                    if let Some(dwds_lemma) = best.get("lemma").and_then(|v| v.as_str()) {
                        if normalize_lemma_search(dwds_lemma) != normalize_lemma_search(&word.lemma)
                            && dwds_lemma != word.lemma
                        {
                            push_proposal(
                                &mut proposals,
                                "lemma",
                                json!(word.lemma),
                                json!(dwds_lemma),
                                "high",
                                "dwds",
                                "DWDS canonical lemma differs from stored lemma",
                            );
                        }
                    }
                    if let Some(wortart) = best.get("wortart").and_then(|v| v.as_str()) {
                        if let Some(mapped) = map_dwds_pos(wortart) {
                            if mapped != word.pos {
                                push_proposal(
                                    &mut proposals,
                                    "pos",
                                    json!(word.pos),
                                    json!(mapped),
                                    "medium",
                                    "dwds",
                                    &format!("DWDS wortart is {wortart}"),
                                );
                            }
                        }
                    }
                }
            }
        }

        if let Some(freq) =
            fetch_json_get(&format!("https://www.dwds.de/api/frequency/?q={encoded}")).await
        {
            let dwds_freq = freq.get("frequency").and_then(|v| v.as_i64());
            let hits = freq.get("hits").and_then(|v| v.as_i64());
            if let Some(class) = dwds_freq {
                let current_meta = metadata_string(&word.metadata, "dwds_frequency");
                let current_str = current_meta.unwrap_or_default();
                if current_str != class.to_string() {
                    let reason = match hits {
                        Some(h) => format!(
                            "DWDS frequency class {class} (hits≈{h}). Editable; corpus rank stays separate."
                        ),
                        None => format!(
                            "DWDS frequency class {class}. Editable; corpus rank stays separate."
                        ),
                    };
                    push_proposal(
                        &mut proposals,
                        "metadata.dwds_frequency",
                        json!(metadata_string(&word.metadata, "dwds_frequency")),
                        json!(class.to_string()),
                        "high",
                        "dwds",
                        &reason,
                    );
                }
            }
        }

        if word.pos == "noun" {
            let (gender, plural) = fetch_de_wiktionary_grammar(&clean_lemma).await;
            if let Some(g) = gender {
                let current = metadata_string(&word.metadata, "gender")
                    .and_then(|s| normalize_gender_token(&s).map(|x| x.to_string()))
                    .unwrap_or_default();
                if current != g {
                    push_proposal(
                        &mut proposals,
                        "metadata.gender",
                        json!(metadata_string(&word.metadata, "gender")),
                        json!(g),
                        "high",
                        "de.wiktionary",
                        "Gender from German Wiktionary inflection table",
                    );
                }
            }
            if let Some(p) = plural {
                let current = metadata_string(&word.metadata, "plural").unwrap_or_default();
                if current != p {
                    push_proposal(
                        &mut proposals,
                        "metadata.plural",
                        json!(metadata_string(&word.metadata, "plural")),
                        json!(p),
                        "medium",
                        "de.wiktionary",
                        "Nominative plural from German Wiktionary",
                    );
                }
            }
        }
    }

    // ZH gloss via Azure Dictionary Lookup, then Translator fallback.
    let azure_from = match word.language.as_str() {
        "de" => "de",
        "en" => "en",
        "ja" => "ja",
        _ => "de",
    };
    let mut zh_proposed: Option<Vec<String>> = None;
    let mut zh_source = "azure_translator";
    if let Some(lookups) = azure_dictionary_lookup(env, azure_from, "zh-Hans", &clean_lemma).await {
        let glosses: Vec<String> = lookups.into_iter().take(3).map(|(t, _, _)| t).collect();
        if !glosses.is_empty() {
            zh_proposed = Some(glosses);
            zh_source = "azure_dictionary";
        }
    }
    if zh_proposed.is_none() {
        if let Some(translated) =
            azure_translate_one(env, azure_from, "zh-Hans", &clean_lemma).await
        {
            zh_proposed = Some(vec![translated]);
            zh_source = "azure_translator";
        }
    }
    if let Some(proposed) = zh_proposed {
        if !zh_lists_equivalent(&word.explanations_zh, &proposed) {
            push_proposal(
                &mut proposals,
                "explanations_zh",
                json!(word.explanations_zh),
                json!(proposed),
                if zh_source == "azure_dictionary" {
                    "medium"
                } else {
                    "low"
                },
                zh_source,
                "Azure Chinese gloss differs from stored explanations_zh",
            );
        }
    }

    // English link candidates from Wiktionary (when missing).
    if !has_en_link && (word.language == "de" || word.language == "ja") {
        let search_url = format!(
            "https://en.wiktionary.org/w/api.php?action=query&list=search&srsearch={encoded}&srlimit=6&format=json"
        );
        if let Some(body) = fetch_json_get(&search_url).await {
            if let Some(arr) = body.pointer("/query/search").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(title) = item.get("title").and_then(|t| t.as_str()) {
                        if title.contains(':') {
                            continue;
                        }
                        if normalize_lemma_search(title) == normalize_lemma_search(&word.lemma) {
                            continue;
                        }
                        push_proposal(
                            &mut proposals,
                            "link.en",
                            Value::Null,
                            json!({
                                "language": "en",
                                "lemma": title,
                                "pos": word.pos,
                            }),
                            "medium",
                            "wiktionary_search",
                            "Candidate English translation link",
                        );
                        break;
                    }
                }
            }
        }
    }

    // Japanese related word via Azure Dictionary Lookup.
    if !has_ja_link && word.language != "ja" {
        let ja_from = if word.language == "en" { "en" } else { "de" };
        let lookup_text = if word.language == "en" {
            clean_lemma.clone()
        } else if let Some(en) = links.iter().find(|l| l.language == "en") {
            en.lemma.clone()
        } else {
            clean_lemma.clone()
        };
        let lookup_from = if word.language != "en" && links.iter().any(|l| l.language == "en") {
            "en"
        } else {
            ja_from
        };
        if let Some(lookups) = azure_dictionary_lookup(env, lookup_from, "ja", &lookup_text).await {
            if let Some((ja_lemma, confidence, _)) = lookups.into_iter().next() {
                let mut zh_for_ja: Vec<String> = word.explanations_zh.clone();
                if zh_for_ja.is_empty() {
                    if let Some(t) = azure_translate_one(env, "ja", "zh-Hans", &ja_lemma).await {
                        zh_for_ja = vec![t];
                    }
                }
                push_proposal(
                    &mut proposals,
                    "link.ja",
                    Value::Null,
                    json!({
                        "language": "ja",
                        "lemma": ja_lemma,
                        "pos": word.pos,
                        "explanations_zh": zh_for_ja,
                    }),
                    if confidence >= 0.5 { "medium" } else { "low" },
                    "azure_dictionary",
                    "Related Japanese lemma from Azure dictionary lookup",
                );
            }
        }
    }

    crate::json_response(
        200,
        &json!({
            "word_id": word.id,
            "fixed": false,
            "proposals": proposals,
        }),
    )
}

#[derive(Deserialize)]
struct ProposeWordBody {
    text: String,
    #[serde(default)]
    language: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct ExistingLemmaRow {
    id: String,
    language: String,
    lemma: String,
    pos: String,
}

const AZURE_DETECT_URL: &str =
    "https://api.cognitive.microsofttranslator.com/detect?api-version=3.0";

fn has_kana(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9D}'
        )
    })
}

fn study_language(code: &str) -> Option<&'static str> {
    match code {
        "de" => Some("de"),
        "en" => Some("en"),
        "ja" => Some("ja"),
        // Kanji-only Japanese lemmas are often detected as Chinese.
        "zh-Hans" | "zh-Hant" | "zh" | "lzh" => Some("ja"),
        other if other.starts_with("zh") => Some("ja"),
        _ => None,
    }
}

fn frequency_list_url(lang: &str) -> Option<&'static str> {
    match lang {
        "de" => Some(
            "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/de/de_50k.txt",
        ),
        "en" => Some(
            "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/en/en_50k.txt",
        ),
        "ja" => Some(
            "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/ja/ja_50k.txt",
        ),
        _ => None,
    }
}

fn frequency_rank_in_list(list: &str, lemma: &str) -> Option<i64> {
    let needle = normalize_lemma_search(lemma);
    if needle.is_empty() {
        return None;
    }
    let mut rank = 0i64;
    for line in list.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let word = match line.rsplit_once(|c: char| c.is_whitespace()) {
            Some((word, count))
                if !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()) =>
            {
                word.trim()
            }
            _ => line,
        };
        if word.is_empty() {
            continue;
        }
        rank += 1;
        if normalize_lemma_search(word) == needle {
            return Some(rank);
        }
    }
    None
}

fn tidy_foreign_lemma(raw: &str) -> Option<String> {
    let s = raw
        .trim()
        .trim_matches(|c: char| c == '"' || c == '「' || c == '」' || c == '『' || c == '』');
    if s.is_empty() || s.chars().count() > 80 {
        return None;
    }
    Some(s.to_string())
}

async fn fetch_text_cached(url: &str) -> Option<String> {
    let cache = Cache::default();
    if let Ok(Some(mut hit)) = cache.get(url, true).await {
        if hit.status_code() == 200 {
            if let Ok(text) = hit.text().await {
                if !text.is_empty() && text.len() <= 2_000_000 {
                    return Some(text);
                }
            }
        }
    }

    let headers = Headers::new();
    let _ = headers.set("User-Agent", WIKTIONARY_USER_AGENT);
    let _ = headers.set("Accept", "text/plain");
    let request = Request::new_with_init(
        url,
        RequestInit::new()
            .with_method(Method::Get)
            .with_headers(headers),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    let text = resp.text().await.ok()?;
    if text.is_empty() || text.len() > 2_000_000 {
        return None;
    }
    if let Ok(mut cached) = Response::ok(text.clone()) {
        let _ = cached
            .headers_mut()
            .set("Cache-Control", "public, max-age=86400");
        let _ = cache.put(url, cached).await;
    }
    Some(text)
}

async fn frequency_rank_for(lang: &str, lemma: &str) -> Option<i64> {
    let url = frequency_list_url(lang)?;
    let list = fetch_text_cached(url).await?;
    frequency_rank_in_list(&list, lemma)
}

async fn azure_detect_language(env: &Env, text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (key, region) = azure_credentials(env).await?;
    let headers = Headers::new();
    headers.set("Ocp-Apim-Subscription-Key", &key).ok()?;
    headers.set("Ocp-Apim-Subscription-Region", &region).ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("User-Agent", WIKTIONARY_USER_AGENT).ok()?;
    let body = json!([{ "Text": text }]);
    let request = Request::new_with_init(
        AZURE_DETECT_URL,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(&serde_json::to_string(&body).ok()?))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    crate::usage::record_azure_chars(env, text.chars().count() as u64).await;
    let azure_json: Value = resp.json().await.ok()?;
    let code = azure_json.pointer("/0/language").and_then(|v| v.as_str())?;
    study_language(code).map(str::to_string)
}

async fn dwds_lemma_and_pos(lemma: &str) -> (Option<String>, Option<String>) {
    let encoded = urlencoding_encode(lemma);
    let Some(snippet) =
        fetch_json_get(&format!("https://www.dwds.de/api/wb/snippet/?q={encoded}")).await
    else {
        return (None, None);
    };
    let Some(arr) = snippet.as_array() else {
        return (None, None);
    };
    let Some(best) = arr.iter().find(|item| {
        item.get("lemma")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }) else {
        return (None, None);
    };
    let dwds_lemma = best
        .get("lemma")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let pos = best
        .get("wortart")
        .and_then(|v| v.as_str())
        .and_then(map_dwds_pos)
        .map(str::to_string);
    (dwds_lemma, pos)
}

async fn dwds_frequency_class(lemma: &str) -> Option<String> {
    let encoded = urlencoding_encode(lemma);
    let freq = fetch_json_get(&format!("https://www.dwds.de/api/frequency/?q={encoded}")).await?;
    freq.get("frequency")
        .and_then(|v| v.as_i64())
        .map(|n| n.to_string())
}

/// Chinese glosses plus the Azure part-of-speech tag of the best hit, when the dictionary has one.
async fn chinese_glosses(env: &Env, from: &str, text: &str) -> (Vec<String>, Option<String>) {
    if let Some(hits) = azure_dictionary_lookup(env, from, "zh-Hans", text).await {
        let pos = hits.first().and_then(|hit| hit.2.clone());
        let glosses: Vec<String> = hits.into_iter().take(3).map(|hit| hit.0).collect();
        if !glosses.is_empty() {
            return (glosses, pos);
        }
    }
    if let Some(translated) = azure_translate_one(env, from, "zh-Hans", text).await {
        return (vec![translated], None);
    }
    (Vec::new(), None)
}

async fn foreign_lemma(env: &Env, from: &str, to: &str, text: &str) -> Option<String> {
    if let Some(hits) = azure_dictionary_lookup(env, from, to, text).await {
        if let Some((lemma, _, _)) = hits.into_iter().next() {
            if let Some(tidy) = tidy_foreign_lemma(&lemma) {
                return Some(tidy);
            }
        }
    }
    let translated = azure_translate_one(env, from, to, text).await?;
    tidy_foreign_lemma(&translated)
}

async fn propose_word(mut req: Request, env: &Env) -> Result<Response> {
    let body: ProposeWordBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    let text = body.text.trim();
    if text.is_empty() {
        return json_err(400, "text required");
    }
    if text.chars().count() > 80 {
        return json_err(400, "enter a single word or short phrase");
    }

    let language = if let Some(raw) = body
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match raw {
            "de" | "en" | "ja" => raw.to_string(),
            _ => return json_err(400, "language must be de, en, or ja"),
        }
    } else if has_kana(text) {
        "ja".to_string()
    } else {
        match azure_detect_language(env, text).await {
            Some(lang) => lang,
            None => {
                return json_err(
                    400,
                    "Could not tell which language this is. Choose German, English, or Japanese.",
                );
            }
        }
    };

    let mut lemma = text.to_string();
    let mut pos = "other".to_string();
    if language == "de" {
        let (dwds_lemma, dwds_pos) = dwds_lemma_and_pos(&lemma).await;
        if let Some(canonical) = dwds_lemma {
            lemma = canonical;
        }
        if let Some(dwds_pos) = dwds_pos {
            pos = dwds_pos;
        }
    }

    let (explanations_zh, azure_pos) = chinese_glosses(env, &language, &lemma).await;
    if pos == "other" {
        if let Some(tag) = azure_pos {
            pos = map_azure_pos(&tag).to_string();
        }
    }

    let (wiki_defs, en_defs) = fetch_wiktionary_definition_bodies(&lemma, &language).await;
    // Prefer Wiktionary POS when DWDS/Azure left the draft as "other".
    if pos == "other" {
        if let Some(wiki_pos) = extract_wiki_pos(&wiki_defs, &language)
            .or_else(|| extract_wiki_pos(&en_defs, &language))
        {
            pos = wiki_pos;
        }
    }

    lemma = normalize_lemma_casing(&language, &pos, &lemma);

    let frequency_rank = frequency_rank_for(&language, &lemma).await;

    let mut metadata = serde_json::Map::new();
    if language == "de" {
        if let Some(class) = dwds_frequency_class(&lemma).await {
            metadata.insert("dwds_frequency".to_string(), json!(class));
        }
        if pos == "noun" {
            let (gender, plural) = fetch_de_wiktionary_grammar(&lemma).await;
            if let Some(gender) = gender {
                metadata.insert("gender".to_string(), json!(gender));
            }
            if let Some(plural) = plural {
                metadata.insert("plural".to_string(), json!(plural));
            }
        }
    }

    let senses_preview =
        build_senses_preview(env, &language, &lemma, &explanations_zh, &wiki_defs, &en_defs)
            .await;

    let targets: &[&str] = match language.as_str() {
        "de" => &["en", "ja"],
        "en" => &["de", "ja"],
        "ja" => &["de", "en"],
        _ => &[],
    };
    let mut links: Vec<Value> = Vec::new();
    for to in targets {
        if let Some(foreign) = foreign_lemma(env, &language, to, &lemma).await {
            let foreign = normalize_lemma_casing(to, &pos, &foreign);
            links.push(json!({
                "language": to,
                "lemma": foreign,
                "pos": pos,
                "explanations_zh": explanations_zh.clone(),
            }));
        }
    }

    let database = db(env)?;
    let lemma_search = normalize_lemma_search(&lemma);
    let existing = database
        .prepare(
            "SELECT id, language, lemma, pos FROM words WHERE language = ? AND lemma_search = ?",
        )
        .bind(&[
            JsValue::from_str(&language),
            JsValue::from_str(&lemma_search),
        ])?
        .all()
        .await?
        .results::<ExistingLemmaRow>()?;

    crate::json_response(
        200,
        &json!({
            "language": language,
            "lemma": lemma,
            "pos": pos,
            "explanations_zh": explanations_zh,
            "frequency_rank": frequency_rank,
            "metadata": Value::Object(metadata),
            "links": links,
            "existing": existing,
            "senses_preview": senses_preview,
        }),
    )
}

/// Only invent new translation stubs when the source lemma is common enough.
/// `frequency_rank` NULL (unknown) → do not create new linked rows.
const LINK_CREATE_MAX_FREQUENCY_RANK: i64 = 10_000;

const WORD_FIX_CURSOR_KEY: &str = "word_fix_cursor";

fn source_allows_new_link_words(frequency_rank: Option<i64>) -> bool {
    matches!(frequency_rank, Some(rank) if (1..=LINK_CREATE_MAX_FREQUENCY_RANK).contains(&rank))
}

async fn read_app_state(database: &D1Database, key: &str) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct StateRow {
        value: String,
    }
    let row = database
        .prepare("SELECT value FROM app_state WHERE key = ?")
        .bind(&[JsValue::from_str(key)])?
        .first::<StateRow>(None)
        .await?;
    Ok(row.map(|r| r.value))
}

async fn write_app_state(database: &D1Database, key: &str, value: &str) -> Result<()> {
    let now = now_secs();
    database
        .prepare(
            "INSERT INTO app_state (key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET
               value = excluded.value,
               updated_at = excluded.updated_at",
        )
        .bind(&[
            JsValue::from_str(key),
            JsValue::from_str(value),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;
    Ok(())
}

/// Next word after `cursor` by id order (wraps to the first id). One row read.
async fn next_word_after_cursor(
    database: &D1Database,
    cursor: &str,
) -> Result<Option<WordRow>> {
    let after = if cursor.is_empty() {
        None
    } else {
        database
            .prepare(&format!(
                "{WORD_SELECT} WHERE id > ? ORDER BY id ASC LIMIT 1"
            ))
            .bind(&[JsValue::from_str(cursor)])?
            .first::<WordRow>(None)
            .await?
    };
    if after.is_some() {
        return Ok(after);
    }
    // Wrap (or cold start with empty cursor).
    database
        .prepare(&format!("{WORD_SELECT} ORDER BY id ASC LIMIT 1"))
        .first::<WordRow>(None)
        .await
}

/// Cloudflare cron: up to 5 cursor steps per minute (`* * * * *`).
/// Advances `app_state.word_fix_cursor` by id; skips already-fixed rows; fixes one unfixed row per step.
pub async fn run_scheduled_word_fix(env: &Env) -> Result<()> {
    const BATCH: usize = 5;
    let database = db(env)?;
    for i in 0..BATCH {
        match advance_word_fix_cursor(env, &database).await {
            Ok(summary) => {
                console_log!("word_fix_cron [{}/{}]: {}", i + 1, BATCH, summary);
                if summary.starts_with("idle:") {
                    break;
                }
            }
            Err(err) => {
                console_error!("word_fix_cron failed: {err}");
                return Err(err);
            }
        }
    }
    Ok(())
}

struct FormOfHit {
    lemma: String,
    label: String,
}

fn percent_decode_basic(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn extract_form_of_lemma_from_html(html: &str) -> Option<String> {
    let marker = "form-of-definition-link";
    let idx = html.find(marker)?;
    let rest = &html[idx..];
    let href_marker = "href=\"/wiki/";
    let h = rest.find(href_marker)?;
    let start = h + href_marker.len();
    let end = rest[start..].find('"').map(|n| start + n)?;
    let mut title = rest[start..end].to_string();
    if let Some((base, _)) = title.split_once('#') {
        title = base.to_string();
    }
    title = percent_decode_basic(&title).replace('_', " ");
    let title = title.trim().to_string();
    if title.is_empty() || title.contains(':') {
        return None;
    }
    Some(title)
}

/// Wiktionary "form of" definitions (e.g. pictured → picture).
fn extract_wiki_form_of(definitions: &Value, word_lang: &str) -> Option<FormOfHit> {
    let root = definitions.as_object()?;
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                let Some(html) = def.get("definition").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !html.contains("form-of-definition") {
                    continue;
                }
                let Some(lemma) = extract_form_of_lemma_from_html(html) else {
                    continue;
                };
                let label = strip_tags(html)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if label.is_empty() {
                    continue;
                }
                return Some(FormOfHit { lemma, label });
            }
        }
    }
    None
}

async fn resolve_canonical_lemma(
    language: &str,
    lemma: &str,
    wiki_defs: &Value,
    en_defs: &Value,
) -> Option<FormOfHit> {
    if let Some(hit) = extract_wiki_form_of(wiki_defs, language)
        .or_else(|| extract_wiki_form_of(en_defs, language))
    {
        if normalize_lemma_search(&hit.lemma) != normalize_lemma_search(lemma) {
            return Some(hit);
        }
    }
    if language == "de" {
        let (dwds_lemma, _) = dwds_lemma_and_pos(lemma).await;
        if let Some(canonical) = dwds_lemma {
            if normalize_lemma_search(&canonical) != normalize_lemma_search(lemma) {
                return Some(FormOfHit {
                    lemma: canonical,
                    label: String::new(),
                });
            }
        }
    }
    None
}

async fn advance_word_fix_cursor(env: &Env, database: &D1Database) -> Result<String> {
    let cursor = read_app_state(database, WORD_FIX_CURSOR_KEY)
        .await?
        .unwrap_or_default();
    let Some(row) = next_word_after_cursor(database, &cursor).await? else {
        return Ok("idle: no words".into());
    };
    // Always advance past this id so the next step is O(1) by primary key.
    write_app_state(database, WORD_FIX_CURSOR_KEY, &row.id).await?;

    if row.fixed != 0 {
        return Ok(format!("skip fixed id={} lemma={}", row.id, row.lemma));
    }

    match fix_word_by_id(env, &row.id).await? {
        Some((_final_id, summary)) => Ok(summary),
        None => Ok(format!("skipped missing id={}", row.id)),
    }
}

async fn fix_word_route(env: &Env, id: &str) -> Result<Response> {
    match fix_word_by_id(env, id).await? {
        Some((final_id, _)) => get_word(env, &final_id).await,
        None => json_err(404, "word not found"),
    }
}

/// Enrich one vocabulary word (same path as the scheduled cron).
/// Returns `None` if the id is missing; otherwise `(final_word_id, summary)`.
/// When a form-of merge redirects the row, `final_word_id` is the surviving target.
async fn fix_word_by_id(env: &Env, id: &str) -> Result<Option<(String, String)>> {
    let database = db(env)?;
    let row = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(id)])?
        .first::<WordRow>(None)
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };

    let mut db_lemma = row.lemma.clone();
    let mut word = word_out(&row);
    let mut clean_lemma = word.lemma.replace('/', "").trim().to_string();
    if clean_lemma.is_empty() {
        mark_word_fixed(&database, &word.id).await?;
        return Ok(Some((
            word.id.clone(),
            format!("skipped empty lemma id={}", word.id),
        )));
    }

    let original_lemma = db_lemma.clone();
    let (wiki_for_form, en_for_form) =
        fetch_wiktionary_definition_bodies(&clean_lemma, &word.language).await;
    let mut lemma_fix_note = String::new();
    if let Some(hit) =
        resolve_canonical_lemma(&word.language, &clean_lemma, &wiki_for_form, &en_for_form)
            .await
    {
        let canon = normalize_lemma_casing(&word.language, &word.pos, hit.lemma.trim());
        let canon_search = normalize_lemma_search(&canon);
        if !canon_search.is_empty() && canon_search != normalize_lemma_search(&clean_lemma) {
            if let Some(existing) =
                find_word_by_lemma(&database, &word.language, &canon_search).await?
            {
                if existing.id != word.id {
                    merge_word_into(
                        &database,
                        &word.id,
                        &existing.id,
                        &original_lemma,
                        &hit.label,
                    )
                    .await?;
                    let Some(merged) = load_word_out(&database, &existing.id).await? else {
                        return Ok(Some((
                            existing.id.clone(),
                            format!(
                                "merged {} → missing target {}",
                                original_lemma, existing.id
                            ),
                        )));
                    };
                    lemma_fix_note = format!(
                        " merged_form={}→{} label={:?}",
                        original_lemma, canon, hit.label
                    );
                    word = merged;
                    // Keep the surviving row's raw DB lemma so casing can still be persisted.
                    db_lemma = existing.lemma.clone();
                    clean_lemma = word.lemma.replace('/', "").trim().to_string();
                } else {
                    rename_word_lemma(
                        &database,
                        &word.id,
                        &canon,
                        &original_lemma,
                        &hit.label,
                    )
                    .await?;
                    lemma_fix_note = format!(
                        " renamed_form={}→{} label={:?}",
                        original_lemma, canon, hit.label
                    );
                    if let Some(updated) = load_word_out(&database, &word.id).await? {
                        word = updated;
                    }
                    db_lemma = canon.clone();
                    clean_lemma = canon;
                }
            } else {
                rename_word_lemma(
                    &database,
                    &word.id,
                    &canon,
                    &original_lemma,
                    &hit.label,
                )
                .await?;
                lemma_fix_note = format!(
                    " renamed_form={}→{} label={:?}",
                    original_lemma, canon, hit.label
                );
                if let Some(updated) = load_word_out(&database, &word.id).await? {
                    word = updated;
                }
                db_lemma = canon.clone();
                clean_lemma = canon;
            }
        }
    }

    let azure_from = match word.language.as_str() {
        "de" | "en" | "ja" => word.language.as_str(),
        _ => "de",
    };
    let encoded = urlencoding_encode(&clean_lemma);

    // --- POS ---
    let mut new_pos = word.pos.clone();
    let mut pos_source = "kept";
    if word.language == "de" {
        if let Some(snippet) =
            fetch_json_get(&format!("https://www.dwds.de/api/wb/snippet/?q={encoded}")).await
        {
            if let Some(arr) = snippet.as_array() {
                if let Some(best) = arr.iter().find(|item| {
                    item.get("lemma")
                        .and_then(|v| v.as_str())
                        .map(|s| !s.is_empty())
                        .unwrap_or(false)
                }) {
                    if let Some(wortart) = best.get("wortart").and_then(|v| v.as_str()) {
                        if let Some(mapped) = map_dwds_pos(wortart) {
                            new_pos = mapped.to_string();
                            pos_source = "dwds";
                        }
                    }
                }
            }
        }
    }

    let (wiki_defs, en_defs) = if lemma_fix_note.is_empty() {
        (wiki_for_form, en_for_form)
    } else {
        fetch_wiktionary_definition_bodies(&clean_lemma, &word.language).await
    };
    if pos_source == "kept" {
        if let Some(pos) = extract_wiki_pos(&wiki_defs, &word.language)
            .or_else(|| extract_wiki_pos(&en_defs, &word.language))
        {
            new_pos = pos;
            pos_source = "wiktionary";
        }
    }

    // --- Chinese definitions ---
    let mut zh_glosses: Vec<String> = Vec::new();
    let mut zh_source = "none";
    if let Some(lookups) = azure_dictionary_lookup(env, azure_from, "zh-Hans", &clean_lemma).await {
        if pos_source == "kept" {
            if let Some((_, _, Some(tag))) = lookups.first() {
                let mapped = map_azure_pos(tag);
                if mapped != "other" {
                    new_pos = mapped.to_string();
                    pos_source = "azure_dictionary";
                }
            }
        }
        zh_glosses = lookups
            .into_iter()
            .take(5)
            .map(|(t, _, _)| t)
            .filter(|t| !t.is_empty())
            .collect();
        if !zh_glosses.is_empty() {
            zh_source = "azure_dictionary";
        }
    }
    if zh_glosses.is_empty() {
        let en_glosses = extract_wiki_english_glosses(&en_defs, &word.language);
        for gloss in en_glosses.into_iter().take(4) {
            if let Some(zh) = azure_translate_one(env, "en", "zh-Hans", &gloss).await {
                if !zh.is_empty() && !zh_glosses.iter().any(|g| g == &zh) {
                    zh_glosses.push(zh);
                }
            }
        }
        if !zh_glosses.is_empty() {
            zh_source = "wiktionary_en+azure";
        }
    }
    if zh_glosses.is_empty() {
        if let Some(zh) = azure_translate_one(env, azure_from, "zh-Hans", &clean_lemma).await {
            zh_glosses.push(zh);
            zh_source = "azure_translator";
        }
    }
    if zh_glosses.is_empty() {
        zh_glosses = word.explanations_zh.clone();
        if !zh_glosses.is_empty() {
            zh_source = "kept";
        }
    }

    // --- Examples (lemma language + Chinese) ---
    let mut examples = extract_wiki_examples(&wiki_defs, &word.language);
    if examples.is_empty() {
        examples = extract_wiki_examples(&en_defs, &word.language);
    }
    examples.truncate(6);
    let mut sense_examples: Vec<SenseExampleIn> = Vec::new();
    for (sentence, maybe_tr) in examples {
        let sentence = strip_tags(&sentence)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if sentence.is_empty() {
            continue;
        }
        let translation_zh = if let Some(tr) = maybe_tr {
            let plain = strip_tags(&tr)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if looks_like_chinese(&plain) {
                Some(plain)
            } else if let Some(zh) = azure_translate_one(env, azure_from, "zh-Hans", &sentence).await
            {
                Some(zh)
            } else {
                Some(plain)
            }
        } else {
            azure_translate_one(env, azure_from, "zh-Hans", &sentence).await
        };
        sense_examples.push(SenseExampleIn {
            sentence,
            translation_zh,
        });
    }

    // Build senses: one Chinese definition each; attach examples to the first sense.
    let mut senses: Vec<SenseIn> = zh_glosses
        .iter()
        .map(|g| SenseIn {
            glosses_zh: vec![g.clone()],
            notes: None,
            examples: None,
        })
        .collect();
    if senses.is_empty() && !sense_examples.is_empty() {
        senses.push(SenseIn {
            glosses_zh: vec![],
            notes: None,
            examples: None,
        });
    }
    if let Some(first) = senses.first_mut() {
        if !sense_examples.is_empty() {
            first.examples = Some(sense_examples);
        }
    }

    if !senses.is_empty() {
        replace_word_senses(&database, &word.id, &senses).await?;
    }

    // Persist POS when changed.
    if new_pos != word.pos {
        let now = now_secs();
        database
            .prepare("UPDATE words SET pos = ?, updated_at = ? WHERE id = ?")
            .bind(&[
                JsValue::from_str(&new_pos),
                JsValue::from_f64(now as f64),
                JsValue::from_str(&word.id),
            ])?
            .run()
            .await?;
        word.pos = new_pos.clone();
    }

    // Dictionary casing: only German nouns keep an initial capital.
    let cased_lemma = normalize_lemma_casing(&word.language, &new_pos, &db_lemma);
    if cased_lemma != db_lemma {
        let now = now_secs();
        database
            .prepare("UPDATE words SET lemma = ?, updated_at = ? WHERE id = ?")
            .bind(&[
                JsValue::from_str(&cased_lemma),
                JsValue::from_f64(now as f64),
                JsValue::from_str(&word.id),
            ])?
            .run()
            .await?;
        word.lemma = cased_lemma.clone();
        clean_lemma = cased_lemma.replace('/', "").trim().to_string();
    } else {
        word.lemma = cased_lemma;
    }

    // DE noun grammar into metadata when useful.
    let mut meta = word.metadata.clone();
    if word.language == "de" && new_pos == "noun" {
        let (gender, plural) = fetch_de_wiktionary_grammar(&clean_lemma).await;
        if let Some(g) = gender {
            if let Some(obj) = meta.as_object_mut() {
                obj.insert("gender".into(), json!(g));
            }
        }
        if let Some(p) = plural {
            if let Some(obj) = meta.as_object_mut() {
                obj.insert("plural".into(), json!(p));
            }
        }
        let meta_str = serde_json::to_string(&meta).unwrap_or_else(|_| "{}".into());
        let now = now_secs();
        database
            .prepare("UPDATE words SET metadata = ?, updated_at = ? WHERE id = ?")
            .bind(&[
                JsValue::from_str(&meta_str),
                JsValue::from_f64(now as f64),
                JsValue::from_str(&word.id),
            ])?
            .run()
            .await?;
        let _ = seed_forms_from_metadata(&database, &word.id, &meta).await;
    }

    // --- Linked EN / JA: drop existing translation links to those langs, then recreate ---
    // New stub rows are only created when the source lemma is frequent (rank ≤ 10k);
    // unknown/NULL rank does not create. New stubs are insert-only (fixed=0) for a later cron pass.
    clear_translation_links_to_langs(&database, &word.id, &["en", "ja"]).await?;
    let allow_create_links = source_allows_new_link_words(word.frequency_rank);

    let mut linked_en: Option<String> = None;
    if word.language != "en" {
        if let Some(lookups) = azure_dictionary_lookup(env, azure_from, "en", &clean_lemma).await {
            if let Some((en_lemma, _, _)) = lookups.into_iter().next() {
                linked_en = Some(en_lemma);
            }
        }
        if linked_en.is_none() {
            linked_en = wiktionary_en_search_candidate(&clean_lemma, &word.lemma).await;
        }
        if let Some(en_lemma) = linked_en.clone() {
            let _ = ensure_translation_link_word(
                &database,
                &word.id,
                "en",
                &en_lemma,
                &new_pos,
                &zh_glosses,
                allow_create_links,
            )
            .await;
        }
    }

    if word.language != "ja" {
        let (lookup_from, lookup_text) = if word.language == "en" {
            ("en", clean_lemma.clone())
        } else if let Some(en) = linked_en.clone() {
            ("en", en)
        } else {
            (azure_from, clean_lemma.clone())
        };
        if let Some(lookups) = azure_dictionary_lookup(env, lookup_from, "ja", &lookup_text).await {
            if let Some((ja_lemma, _, _)) = lookups.into_iter().next() {
                let mut zh_for_ja = zh_glosses.clone();
                if zh_for_ja.is_empty() {
                    if let Some(t) = azure_translate_one(env, "ja", "zh-Hans", &ja_lemma).await {
                        zh_for_ja = vec![t];
                    }
                }
                let _ = ensure_translation_link_word(
                    &database,
                    &word.id,
                    "ja",
                    &ja_lemma,
                    &new_pos,
                    &zh_for_ja,
                    allow_create_links,
                )
                .await;
            }
        }
    }

    mark_word_fixed(&database, &word.id).await?;

    let summary = format!(
        "fixed id={} lemma={} pos={}->{} ({}) zh={} ({}) examples={}{}",
        word.id,
        word.lemma,
        word.pos,
        new_pos,
        pos_source,
        zh_glosses.len(),
        zh_source,
        senses
            .first()
            .and_then(|s| s.examples.as_ref())
            .map(|e| e.len())
            .unwrap_or(0),
        lemma_fix_note
    );
    Ok(Some((word.id, summary)))
}

/// `fixed = 1` means the enrichment pipeline finished (cron, POST …/fix,
/// create_word after insert, or missing-article repair). It is not a manual
/// "looks good" flag — clients should run Fix rather than PATCHing `fixed`.
async fn mark_word_fixed(database: &D1Database, word_id: &str) -> Result<()> {
    let now = now_secs();
    database
        .prepare("UPDATE words SET fixed = 1, updated_at = ? WHERE id = ?")
        .bind(&[
            JsValue::from_f64(now as f64),
            JsValue::from_str(word_id),
        ])?
        .run()
        .await?;
    Ok(())
}

async fn fetch_wiktionary_definition_bodies(lemma: &str, lang: &str) -> (Value, Value) {
    let encoded = urlencoding_encode(lemma);
    let wiki_lang = match lang {
        "de" => "de",
        "en" => "en",
        "ja" => "ja",
        _ => "en",
    };
    let def_url =
        format!("https://{wiki_lang}.wiktionary.org/api/rest_v1/page/definition/{encoded}");
    let en_def_url = format!("https://en.wiktionary.org/api/rest_v1/page/definition/{encoded}");

    let mut definitions = Value::Null;
    if let Ok(mut resp) = fetch_wiktionary(&def_url).await {
        if resp.status_code() >= 200 && resp.status_code() < 300 {
            if let Ok(body) = resp.json::<Value>().await {
                definitions = body;
            }
        }
    }
    let mut en_definitions = Value::Null;
    if wiki_lang != "en" {
        if let Ok(mut resp) = fetch_wiktionary(&en_def_url).await {
            if resp.status_code() >= 200 && resp.status_code() < 300 {
                if let Ok(body) = resp.json::<Value>().await {
                    en_definitions = body;
                }
            }
        }
    } else {
        en_definitions = definitions.clone();
    }
    (definitions, en_definitions)
}

fn map_wiktionary_pos(raw: &str) -> Option<&'static str> {
    let t = raw.trim().to_ascii_lowercase();
    if t.contains("adverb") {
        Some("adverb")
    } else if t.contains("verb") {
        Some("verb")
    } else if t.contains("noun") || t.contains("substantiv") {
        Some("noun")
    } else if t.contains("adjective") || t.contains("adjektiv") {
        Some("adjective")
    } else {
        None
    }
}

fn wiki_key_matches(key: &str, word_lang: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    match word_lang {
        "de" => k == "de" || k.starts_with("german") || k.starts_with("deutsch"),
        "en" => k == "en" || k.starts_with("english"),
        "ja" => k == "ja" || k.starts_with("japanese") || k.contains("日本語"),
        _ => false,
    }
}

fn section_matches_language(section: &Value, word_lang: &str, map_key: &str) -> bool {
    if wiki_key_matches(map_key, word_lang) {
        return true;
    }
    let Some(lang) = section.get("language").and_then(|v| v.as_str()) else {
        return false;
    };
    wiki_key_matches(lang, word_lang)
}

fn extract_wiki_pos(definitions: &Value, word_lang: &str) -> Option<String> {
    let root = definitions.as_object()?;
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            if let Some(pos) = section
                .get("partOfSpeech")
                .and_then(|v| v.as_str())
                .and_then(map_wiktionary_pos)
            {
                return Some(pos.to_string());
            }
        }
    }
    None
}

fn extract_wiki_english_glosses(definitions: &Value, word_lang: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(root) = definitions.as_object() else {
        return out;
    };
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                let Some(html) = def.get("definition").and_then(|v| v.as_str()) else {
                    continue;
                };
                let plain = strip_tags(html)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if plain.is_empty() || looks_like_chinese(&plain) {
                    continue;
                }
                // Prefer short gloss tokens when the definition is "even, actually, in fact".
                for part in plain.split(&[';', ';', '('][..]) {
                    let t = part.trim().trim_matches(|c: char| c == ')' || c == '.');
                    if t.len() >= 2 && t.len() <= 48 && !out.iter().any(|x| x == t) {
                        out.push(t.to_string());
                    }
                }
                if out.len() >= 8 {
                    return out;
                }
            }
        }
    }
    out
}

/// Read-only Wiktionary preview for `/languages/words/propose` (same caps as fix).
async fn build_senses_preview(
    env: &Env,
    language: &str,
    _lemma: &str,
    explanations_zh: &[String],
    wiki_defs: &Value,
    en_defs: &Value,
) -> Vec<Value> {
    let azure_from = match language {
        "de" | "en" | "ja" => language,
        _ => "de",
    };

    let mut zh_glosses: Vec<String> = explanations_zh
        .iter()
        .cloned()
        .filter(|g| !g.trim().is_empty())
        .take(5)
        .collect();
    if zh_glosses.is_empty() {
        let en_glosses = extract_wiki_english_glosses(en_defs, language);
        for gloss in en_glosses.into_iter().take(4) {
            if let Some(zh) = azure_translate_one(env, "en", "zh-Hans", &gloss).await {
                if !zh.is_empty() && !zh_glosses.iter().any(|g| g == &zh) {
                    zh_glosses.push(zh);
                }
            }
        }
    }

    let mut examples = extract_wiki_examples(wiki_defs, language);
    if examples.is_empty() {
        examples = extract_wiki_examples(en_defs, language);
    }
    examples.truncate(6);

    let mut preview_examples: Vec<Value> = Vec::new();
    for (sentence, maybe_tr) in examples {
        let sentence = strip_tags(&sentence)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if sentence.is_empty() {
            continue;
        }
        let translation_zh = if let Some(tr) = maybe_tr {
            let plain = strip_tags(&tr)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if looks_like_chinese(&plain) {
                Some(plain)
            } else {
                azure_translate_one(env, azure_from, "zh-Hans", &sentence)
                    .await
                    .or(Some(plain))
            }
        } else {
            azure_translate_one(env, azure_from, "zh-Hans", &sentence).await
        };
        preview_examples.push(json!({
            "sentence": sentence,
            "translation_zh": translation_zh,
        }));
    }

    if zh_glosses.is_empty() && preview_examples.is_empty() {
        return Vec::new();
    }

    let mut senses: Vec<Value> = zh_glosses
        .into_iter()
        .map(|g| {
            json!({
                "glosses_zh": [g],
                "examples": [],
            })
        })
        .collect();
    if senses.is_empty() {
        senses.push(json!({
            "glosses_zh": [],
            "examples": [],
        }));
    }
    if let Some(first) = senses.first_mut() {
        if let Some(obj) = first.as_object_mut() {
            obj.insert("examples".into(), Value::Array(preview_examples));
        }
    }
    senses
}

fn extract_wiki_examples(definitions: &Value, word_lang: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Some(root) = definitions.as_object() else {
        return out;
    };
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                if let Some(parsed) = def.get("parsedExamples").and_then(|v| v.as_array()) {
                    for item in parsed {
                        let Some(ex) = item.get("example").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let dedupe = strip_tags(ex).to_ascii_lowercase();
                        if dedupe.is_empty() || !seen.insert(dedupe) {
                            continue;
                        }
                        let tr = item
                            .get("translation")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        out.push((ex.to_string(), tr));
                    }
                }
                if let Some(examples) = def.get("examples").and_then(|v| v.as_array()) {
                    for item in examples {
                        if let Some(ex) = item.as_str() {
                            let dedupe = strip_tags(ex).to_ascii_lowercase();
                            if dedupe.is_empty() || !seen.insert(dedupe) {
                                continue;
                            }
                            out.push((ex.to_string(), None));
                        }
                    }
                }
            }
        }
    }
    out
}

fn looks_like_chinese(text: &str) -> bool {
    let mut han = 0usize;
    let mut letters = 0usize;
    for c in text.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) {
            han += 1;
        } else if c.is_ascii_alphabetic() {
            letters += 1;
        }
    }
    han > 0 && han >= letters
}

async fn wiktionary_en_search_candidate(clean_lemma: &str, original_lemma: &str) -> Option<String> {
    let encoded = urlencoding_encode(clean_lemma);
    let search_url = format!(
        "https://en.wiktionary.org/w/api.php?action=query&list=search&srsearch={encoded}&srlimit=6&format=json"
    );
    let body = fetch_json_get(&search_url).await?;
    let arr = body.pointer("/query/search")?.as_array()?;
    for item in arr {
        let title = item.get("title")?.as_str()?;
        if title.contains(':') {
            continue;
        }
        if normalize_lemma_search(title) == normalize_lemma_search(original_lemma) {
            continue;
        }
        return Some(title.to_string());
    }
    None
}

async fn clear_translation_links_to_langs(
    database: &D1Database,
    word_id: &str,
    langs: &[&str],
) -> Result<()> {
    let links = load_links(database, word_id).await.unwrap_or_default();
    for link in links {
        if !langs.iter().any(|l| link.language == *l) {
            continue;
        }
        // Outgoing: this word → link
        database
            .prepare(
                "DELETE FROM word_links WHERE from_word_id = ? AND to_word_id = ? AND relation = 'translation'",
            )
            .bind(&[
                JsValue::from_str(word_id),
                JsValue::from_str(&link.id),
            ])?
            .run()
            .await?;
        // Incoming: link → this word
        database
            .prepare(
                "DELETE FROM word_links WHERE from_word_id = ? AND to_word_id = ? AND relation = 'translation'",
            )
            .bind(&[
                JsValue::from_str(&link.id),
                JsValue::from_str(word_id),
            ])?
            .run()
            .await?;
    }
    Ok(())
}

async fn ensure_translation_link_word(
    database: &D1Database,
    from_word_id: &str,
    language: &str,
    lemma: &str,
    pos: &str,
    explanations_zh: &[String],
    allow_create: bool,
) -> Result<String> {
    if lemma.trim().is_empty() {
        return Ok(String::new());
    }
    let pos = normalize_pos(pos);
    let lemma = normalize_lemma_casing(language, &pos, lemma.trim());
    let lemma_search = normalize_lemma_search(&lemma);
    if let Some(existing) = find_word_by_lemma(database, language, &lemma_search).await? {
        insert_link(database, from_word_id, &existing.id, "translation", None).await?;
        return Ok(existing.id);
    }
    if !allow_create {
        return Ok(String::new());
    }

    // Insert-only stub: leave fixed=0 so a later cursor pass enriches it.
    let id = new_id("w");
    let now = now_secs();
    let explanations = serde_json::to_string(explanations_zh).unwrap_or_else(|_| "[]".into());
    database
        .prepare(
            "INSERT INTO words (id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, 0, ?, '{}', ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&id),
            JsValue::from_str(language),
            JsValue::from_str(&lemma),
            JsValue::from_str(&lemma_search),
            JsValue::from_str(&pos),
            JsValue::from_str(&explanations),
            JsValue::from_f64(now as f64),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;
    insert_link(database, from_word_id, &id, "translation", None).await?;
    Ok(id)
}

#[cfg(test)]
mod lemma_casing_tests {
    use super::{capitalize_first_letter, normalize_lemma_casing};

    #[test]
    fn english_nouns_lowercase() {
        assert_eq!(normalize_lemma_casing("en", "noun", "Monastery"), "monastery");
        assert_eq!(normalize_lemma_casing("en", "verb", "Deceive"), "deceive");
    }

    #[test]
    fn german_nouns_capitalized() {
        assert_eq!(normalize_lemma_casing("de", "noun", "schiff"), "Schiff");
        assert_eq!(normalize_lemma_casing("de", "noun", "SCHIFF"), "Schiff");
        assert_eq!(normalize_lemma_casing("de", "noun", "übernachtung"), "Übernachtung");
    }

    #[test]
    fn german_non_nouns_lowercase() {
        assert_eq!(normalize_lemma_casing("de", "verb", "Gehen"), "gehen");
        assert_eq!(normalize_lemma_casing("de", "adjective", "Schön"), "schön");
        assert_eq!(normalize_lemma_casing("de", "adverb", "Oft"), "oft");
    }

    #[test]
    fn japanese_unchanged() {
        assert_eq!(normalize_lemma_casing("ja", "noun", "寿司"), "寿司");
        assert_eq!(normalize_lemma_casing("ja", "noun", "Sushi"), "Sushi");
    }

    #[test]
    fn capitalize_skips_non_letters() {
        assert_eq!(capitalize_first_letter("123abc"), "123Abc");
    }
}
