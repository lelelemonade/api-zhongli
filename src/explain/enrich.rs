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
                "SELECT id, language, lemma, lemma_search, pos, learned, explanations_zh, metadata, frequency_rank, version, created_at, updated_at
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
