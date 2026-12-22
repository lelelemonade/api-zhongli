async fn stats(env: &Env) -> Result<Response> {
    if let Ok(kv) = env.kv(LANGUAGES_CACHE_KV) {
        match kv.get(STATS_KV_KEY).text().await {
            Ok(Some(cached)) => {
                if let Ok(value) = serde_json::from_str::<Value>(&cached) {
                    return crate::json_response(200, &value);
                }
            }
            Ok(None) => {}
            Err(err) => console_log!("languages stats kv get: {err}"),
        }
    }

    let body = load_stats_from_d1(env).await?;
    if let Ok(kv) = env.kv(LANGUAGES_CACHE_KV) {
        if let Ok(putter) = kv.put(STATS_KV_KEY, body.to_string()) {
            if let Err(err) = putter.expiration_ttl(STATS_KV_TTL_SECS).execute().await {
                console_log!("languages stats kv put: {err}");
            }
        }
    }
    crate::json_response(200, &body)
}

async fn load_stats_from_d1(env: &Env) -> Result<Value> {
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

    Ok(json!({ "languages": by_language }))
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

    let fts_q = if q.trim().is_empty() {
        None
    } else {
        fts_match_query(&q)
    };
    // Qualify columns when joining FTS so ORDER BY / filters hit `words`.
    let c = if fts_q.is_some() { "words." } else { "" };
    let mut sql = if fts_q.is_some() {
        format!("{WORD_SELECT_FTS} WHERE words_fts MATCH ?")
    } else {
        format!("{WORD_SELECT} WHERE 1=1")
    };
    let mut binds: Vec<JsValue> = Vec::new();
    if let Some(match_q) = &fts_q {
        binds.push(JsValue::from_str(match_q));
    }

    if let Some(lang) = &lang {
        sql.push_str(&format!(" AND {c}language = ?"));
        binds.push(JsValue::from_str(lang));
    }
    if let Some(pos) = &pos {
        sql.push_str(&format!(" AND {c}pos = ?"));
        binds.push(JsValue::from_str(pos));
    }
    if let Some(learned) = learned {
        sql.push_str(&format!(" AND {c}learned = ?"));
        binds.push(JsValue::from_f64(learned as f64));
    }

    match sort.as_str() {
        "newest" => {
            // Cursor: "newest|{created_at}|{id}"
            if let Some(cursor) = &cursor {
                let parts: Vec<&str> = cursor.splitn(3, '|').collect();
                if parts.len() == 3 && parts[0] == "newest" {
                    if let Ok(created) = parts[1].parse::<i64>() {
                        sql.push_str(&format!(
                            " AND ({c}created_at < ? OR ({c}created_at = ? AND {c}id < ?))",
                        ));
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_str(parts[2]));
                    }
                }
            }
            sql.push_str(&format!(" ORDER BY {c}created_at DESC, {c}id DESC LIMIT ?"));
        }
        "oldest" => {
            // Cursor: "oldest|{created_at}|{id}"
            if let Some(cursor) = &cursor {
                let parts: Vec<&str> = cursor.splitn(3, '|').collect();
                if parts.len() == 3 && parts[0] == "oldest" {
                    if let Ok(created) = parts[1].parse::<i64>() {
                        sql.push_str(&format!(
                            " AND ({c}created_at > ? OR ({c}created_at = ? AND {c}id > ?))",
                        ));
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_f64(created as f64));
                        binds.push(JsValue::from_str(parts[2]));
                    }
                }
            }
            sql.push_str(&format!(" ORDER BY {c}created_at ASC, {c}id ASC LIMIT ?"));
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
                        sql.push_str(&format!(
                            " AND {c}frequency_rank IS NULL AND ({c}lemma_search > ? OR ({c}lemma_search = ? AND {c}id > ?))",
                        ));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(id_c));
                    } else if let Ok(rank) = rank_raw.parse::<i64>() {
                        sql.push_str(&format!(
                            " AND (
                                ({c}frequency_rank IS NOT NULL AND {c}frequency_rank > ?)
                                OR ({c}frequency_rank IS NOT NULL AND {c}frequency_rank = ? AND ({c}lemma_search > ? OR ({c}lemma_search = ? AND {c}id > ?)))
                                OR {c}frequency_rank IS NULL
                              )",
                        ));
                        binds.push(JsValue::from_f64(rank as f64));
                        binds.push(JsValue::from_f64(rank as f64));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(lemma_c));
                        binds.push(JsValue::from_str(id_c));
                    }
                } else if parts.len() == 1 {
                    // Legacy id-only cursor.
                    sql.push_str(&format!(" AND {c}id > ?"));
                    binds.push(JsValue::from_str(cursor));
                }
            }
            sql.push_str(&format!(
                " ORDER BY ({c}frequency_rank IS NULL) ASC, {c}frequency_rank ASC, {c}lemma_search ASC, {c}id ASC LIMIT ?",
            ));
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

async fn load_word_out(database: &D1Database, id: &str) -> Result<Option<WordOut>> {
    let row = database
        .prepare(&format!("{WORD_SELECT} WHERE id = ?"))
        .bind(&[JsValue::from_str(id)])?
        .first::<WordRow>(None)
        .await?;
    Ok(row.as_ref().map(word_out))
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
