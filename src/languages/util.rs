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
        version: row.version,
        enrich_target_version: WORD_ENRICH_TARGET_VERSION,
        created_at: row.created_at,
        updated_at: row.updated_at,
        matched_form: None,
    }
}

const WORD_SELECT: &str = "SELECT id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, frequency_rank, version, created_at, updated_at FROM words";
/// FTS-first list: MATCH then join so D1 does not scan all language/learned rows.
const WORD_SELECT_FTS: &str = "SELECT words.id, words.language, words.lemma, words.lemma_search, words.pos, words.learned, words.explanations_zh, words.metadata, words.frequency_rank, words.version, words.created_at, words.updated_at FROM words_fts f JOIN words ON words.id = f.word_id";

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
