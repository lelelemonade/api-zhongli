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
        let _ = reindex_word_fts(database, &existing.id).await;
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
    let _ = reindex_word_fts(database, &id).await;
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

    fn push_form(forms: &mut Vec<FormIn>, surface: &str, label: &str) {
        let t = surface.trim();
        if t.is_empty() {
            return;
        }
        if forms.iter().any(|f| {
            normalize_lemma_search(&f.surface) == normalize_lemma_search(t)
                && f.label.as_deref().unwrap_or("") == label
        }) {
            return;
        }
        forms.push(FormIn {
            surface: t.to_string(),
            label: Some(label.into()),
        });
    }

    if let Some(pp) = metadata.get("participle_ii").and_then(|v| v.as_str()) {
        push_form(&mut forms, pp, "Partizip II");
    }
    if let Some(pl) = metadata.get("plural").and_then(|v| v.as_str()) {
        push_form(&mut forms, pl, "Plural");
    }
    if let Some(v) = metadata.get("praesens_3sg").and_then(|v| v.as_str()) {
        push_form(&mut forms, v, "Präsens");
    }
    if let Some(v) = metadata.get("praeteritum").and_then(|v| v.as_str()) {
        push_form(&mut forms, v, "Präteritum");
    }
    if let Some(v) = metadata.get("konjunktiv_ii").and_then(|v| v.as_str()) {
        push_form(&mut forms, v, "Konjunktiv II");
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
