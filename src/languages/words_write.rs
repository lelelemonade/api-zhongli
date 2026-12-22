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
    let _ = delete_word_fts(database, source_id).await;
    let _ = reindex_word_fts(database, target_id).await;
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
    let _ = reindex_word_fts(database, word_id).await;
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
    let _ = reindex_word_fts(database, word_id).await;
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
    } else {
        let _ = reindex_word_fts(&database, &id).await;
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
        } else {
            let _ = reindex_word_fts(&database, id).await;
        }
    } else {
        let _ = reindex_word_fts(&database, id).await;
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
