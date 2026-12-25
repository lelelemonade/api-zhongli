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
    if word.version >= WORD_ENRICH_TARGET_VERSION {
        return crate::json_response(
            200,
            &json!({
                "word_id": word.id,
                "version": word.version,
                "enrich_target_version": WORD_ENRICH_TARGET_VERSION,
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
            "version": word.version,
            "enrich_target_version": WORD_ENRICH_TARGET_VERSION,
            "proposals": proposals,
        }),
    )
}
