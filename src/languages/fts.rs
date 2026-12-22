/// Rebuild the FTS document for one word from current lemma / forms / senses.
async fn reindex_word_fts(database: &D1Database, word_id: &str) -> Result<()> {
    let word = database
        .prepare("SELECT id, language, lemma_search, explanations_zh FROM words WHERE id = ?")
        .bind(&[JsValue::from_str(word_id)])?
        .first::<FtsWordRow>(None)
        .await?;
    let Some(word) = word else {
        delete_word_fts(database, word_id).await?;
        return Ok(());
    };

    #[derive(Deserialize)]
    struct FormSearchRow {
        surface_search: String,
    }
    #[derive(Deserialize)]
    struct SenseGlossRow {
        glosses_zh: String,
    }

    let forms = database
        .prepare("SELECT surface_search FROM word_forms WHERE word_id = ?")
        .bind(&[JsValue::from_str(word_id)])?
        .all()
        .await?
        .results::<FormSearchRow>()
        .unwrap_or_default();
    let senses = database
        .prepare("SELECT glosses_zh FROM word_senses WHERE word_id = ?")
        .bind(&[JsValue::from_str(word_id)])?
        .all()
        .await?
        .results::<SenseGlossRow>()
        .unwrap_or_default();

    let mut parts: Vec<String> = Vec::new();
    parts.push(word.lemma_search.clone());
    for f in &forms {
        if !f.surface_search.is_empty() {
            parts.push(f.surface_search.clone());
        }
    }
    parts.push(json_strings_to_search_text(&word.explanations_zh));
    for s in &senses {
        parts.push(json_strings_to_search_text(&s.glosses_zh));
    }
    let text = parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    delete_word_fts(database, word_id).await?;
    if text.is_empty() {
        return Ok(());
    }
    database
        .prepare("INSERT INTO words_fts (word_id, language, text) VALUES (?, ?, ?)")
        .bind(&[
            JsValue::from_str(&word.id),
            JsValue::from_str(&word.language),
            JsValue::from_str(&text),
        ])?
        .run()
        .await?;
    Ok(())
}

async fn delete_word_fts(database: &D1Database, word_id: &str) -> Result<()> {
    database
        .prepare("DELETE FROM words_fts WHERE word_id = ?")
        .bind(&[JsValue::from_str(word_id)])?
        .run()
        .await?;
    Ok(())
}

#[derive(Deserialize)]
struct FtsWordRow {
    id: String,
    language: String,
    lemma_search: String,
    explanations_zh: String,
}

fn json_strings_to_search_text(raw: &str) -> String {
    if let Ok(arr) = serde_json::from_str::<Vec<String>>(raw) {
        return arr
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    raw.replace(['[', ']', '"', ',', '\\'], " ")
}

/// Build an FTS5 MATCH query from the user search box.
/// ASCII tokens get a prefix star; CJK / other tokens match exactly.
fn fts_match_query(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut tokens: Vec<String> = Vec::new();
    let norm = normalize_lemma_search(trimmed);
    for t in norm.split_whitespace() {
        if !t.is_empty() {
            tokens.push(t.to_string());
        }
    }
    let raw_token = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if tokens.is_empty() && !raw_token.is_empty() {
        tokens.push(raw_token.clone());
    }

    let mut and_parts: Vec<String> = Vec::new();
    for token in &tokens {
        let escaped = token.replace('"', "");
        if escaped.is_empty() {
            continue;
        }
        if fts_token_is_prefixable(&escaped) {
            and_parts.push(format!("\"{escaped}\"*"));
        } else {
            and_parts.push(format!("\"{escaped}\""));
        }
    }
    if and_parts.is_empty() {
        return None;
    }
    let primary = and_parts.join(" AND ");

    // Gloss search often uses the raw (non-lowercased) Chinese string.
    let raw_escaped = raw_token.replace('"', "");
    if !raw_escaped.is_empty()
        && !tokens.iter().any(|t| t == &raw_escaped)
        && !fts_token_is_prefixable(&raw_escaped)
    {
        return Some(format!("({primary}) OR \"{raw_escaped}\""));
    }
    Some(primary)
}

fn fts_token_is_prefixable(token: &str) -> bool {
    token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '\'' | '.'))
}
