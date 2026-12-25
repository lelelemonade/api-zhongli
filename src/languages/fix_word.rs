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
        mark_word_version(&database, &word.id).await?;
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

    // --- Senses: Wiktionary multi-POS + per-definition examples (ZH via Azure) ---
    let wiki_bundles = extract_wiki_sense_bundles(&en_defs, &word.language);
    let wiki_bundles = if wiki_bundles.is_empty() {
        extract_wiki_sense_bundles(&wiki_defs, &word.language)
    } else {
        wiki_bundles
    };
    let wiki_pos_list: Vec<String> = {
        let mut seen = std::collections::HashSet::new();
        wiki_bundles
            .iter()
            .filter_map(|b| b.pos.as_ref())
            .filter(|p| seen.insert((*p).clone()))
            .cloned()
            .collect()
    };
    if pos_source == "kept" {
        if let Some(pos) = wiki_pos_list.first() {
            new_pos = pos.clone();
            pos_source = "wiktionary";
        }
    }

    let mut senses = build_enriched_senses(
        env,
        azure_from,
        &zh_glosses,
        &wiki_bundles,
        &new_pos,
    )
    .await;
    if senses.is_empty() && !zh_glosses.is_empty() {
        senses = zh_glosses
            .iter()
            .map(|g| SenseIn {
                glosses_zh: vec![g.clone()],
                notes: None,
                examples: None,
            })
            .collect();
    }

    if !senses.is_empty() {
        replace_word_senses(&database, &word.id, &senses).await?;
        // Keep flat explanations_zh in sync with sense glosses.
        let flat: Vec<String> = senses
            .iter()
            .flat_map(|s| s.glosses_zh.iter().cloned())
            .collect();
        if !flat.is_empty() {
            zh_glosses = flat;
            let explanations =
                serde_json::to_string(&zh_glosses).unwrap_or_else(|_| "[]".into());
            let now = now_secs();
            database
                .prepare("UPDATE words SET explanations_zh = ?, updated_at = ? WHERE id = ?")
                .bind(&[
                    JsValue::from_str(&explanations),
                    JsValue::from_f64(now as f64),
                    JsValue::from_str(&word.id),
                ])?
                .run()
                .await?;
        }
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

    // DE grammar / verb principal parts into metadata + word_forms.
    let mut meta = word.metadata.clone();
    if word.language == "de" {
        if let Some(obj) = meta.as_object_mut() {
            if wiki_pos_list.len() > 1 {
                obj.insert("wiktionary_pos".into(), json!(wiki_pos_list));
            }
        }
        if new_pos == "noun" {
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
        }
        if new_pos == "verb" {
            let verb = fetch_de_wiktionary_verb_forms(&clean_lemma).await;
            if let Some(obj) = meta.as_object_mut() {
                if let Some(v) = verb.praesens_3sg {
                    obj.insert("praesens_3sg".into(), json!(v));
                }
                if let Some(v) = verb.praeteritum {
                    obj.insert("praeteritum".into(), json!(v));
                }
                if let Some(v) = verb.participle_ii {
                    obj.insert("participle_ii".into(), json!(v));
                }
                if let Some(v) = verb.hilfsverb {
                    obj.insert("hilfsverb".into(), json!(v));
                }
                if let Some(v) = verb.konjunktiv_ii {
                    obj.insert("konjunktiv_ii".into(), json!(v));
                }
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
    } else if wiki_pos_list.len() > 1 {
        if let Some(obj) = meta.as_object_mut() {
            obj.insert("wiktionary_pos".into(), json!(wiki_pos_list));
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
    }

    // --- Linked EN / JA: drop existing translation links to those langs, then recreate ---
    // New stub rows are only created when the source lemma is frequent (rank ≤ 10k);
    // unknown/NULL rank does not create. New stubs are insert-only (version=0) for a later cron pass.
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

    mark_word_version(&database, &word.id).await?;

    let example_count: usize = senses
        .iter()
        .filter_map(|s| s.examples.as_ref())
        .map(|e| e.len())
        .sum();
    let summary = format!(
        "enriched id={} lemma={} pos={}->{} ({}) zh={} ({}) senses={} examples={} version={}{}",
        word.id,
        word.lemma,
        word.pos,
        new_pos,
        pos_source,
        zh_glosses.len(),
        zh_source,
        senses.len(),
        example_count,
        WORD_ENRICH_TARGET_VERSION,
        lemma_fix_note
    );
    Ok(Some((word.id, summary)))
}

/// Stamp the row at the current enrich target after cron / POST …/fix / create.
async fn mark_word_version(database: &D1Database, word_id: &str) -> Result<()> {
    let now = now_secs();
    database
        .prepare("UPDATE words SET version = ?, updated_at = ? WHERE id = ?")
        .bind(&[
            JsValue::from_f64(WORD_ENRICH_TARGET_VERSION as f64),
            JsValue::from_f64(now as f64),
            JsValue::from_str(word_id),
        ])?
        .run()
        .await?;
    Ok(())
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

    // Insert-only stub: leave version=0 so a later cursor pass enriches it.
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
